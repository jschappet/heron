#!/usr/bin/env python3
"""Copy the current Enter Workspace snapshot between Heron sites using curl."""

import argparse
import json
import re
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path
from urllib.parse import urljoin, urlsplit

UPLOAD_PATH = re.compile(r"/assets/images/uploads/([a-zA-Z0-9_-]+\.(?:png|jpe?g|webp))", re.I)
STORY_LINK = re.compile(r"(!?\[[^\]\n]*\]\(<?)([^>\s)]+)(>?\))")
PHOTO_FIELDS = ("beforePhoto", "afterPhoto")


def origin(value):
    url = urlsplit(value)
    if (url.scheme != "https" and not (url.scheme == "http" and url.hostname in {"localhost", "127.0.0.1"})) \
            or not url.hostname or url.username or url.password or url.path not in {"", "/"} \
            or url.query or url.fragment:
        raise argparse.ArgumentTypeError("Use an HTTPS site origin with no path, such as https://mydev.regenerateskagit.org")
    return f"{url.scheme}://{url.netloc}"


def request(site, cookies, path, *options, data=None, missing_ok=False):
    command = [
        "curl", "--silent", "--show-error", "--output", "-", "--write-out", "\n%{http_code}",
        "--max-time", "120", "--cookie", str(cookies), *options, f"{site}{path}",
    ]
    result = subprocess.run(command, input=data, capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors="replace").strip() or "curl failed")
    body, _, code = result.stdout.rpartition(b"\n")
    status = int(code)
    if status == 404 and missing_ok:
        return None
    if not 200 <= status < 300:
        raise ValueError(f"Heron returned HTTP {status} for {path}")
    return body


def upload_path(location):
    if not isinstance(location, str):
        return None
    path = "/" + urlsplit(location).path.lstrip("./")
    path = path.removeprefix("/webroot")
    return path if UPLOAD_PATH.fullmatch(path) else None


def visit_photos(tree, transform):
    for commit in tree.get("commits") or []:
        for result in commit["results"]:
            for field in PHOTO_FIELDS:
                if result.get(field):
                    result[field] = transform(result[field])
        if isinstance(commit.get("storyMarkdown"), str):
            commit["storyMarkdown"] = STORY_LINK.sub(
                lambda match: match[1] + transform(match[2], story=True) + match[3],
                commit["storyMarkdown"],
            )


def workspace_tree(details):
    tree = json.loads(details)
    if not isinstance(tree, dict) or tree.get("version") != 1 or not isinstance(tree.get("entries"), list) \
            or not isinstance(tree.get("trashedIds"), list):
        raise ValueError("The file does not contain a supported Enter Workspace snapshot")
    return tree


def export_workspace(args):
    target = Path(args.bundle).resolve()
    if target.exists():
        raise ValueError("Choose a new export directory")
    source_id = str(uuid.UUID(args.workspace))
    response = request(args.site, args.cookies, f"/api/drafts/document/{source_id}")
    draft = json.loads(response)
    if draft.get("doc_type") != "enter_workspace":
        raise ValueError("This draft is not an Enter Workspace")
    tree = workspace_tree(draft["details"])
    photos = set()

    def collect(location, story=False):
        path = upload_path(location)
        # Only copy standalone, same-site Story uploads or known Commit locations.
        if path and (not story or path in photos or urlsplit(location).netloc in {"", urlsplit(args.site).netloc}):
            photos.add(path)
        return location

    visit_photos(tree, collect)
    with tempfile.TemporaryDirectory(dir=target.parent, prefix=".enter-export-") as temp:
        bundle = Path(temp) / "workspace"
        bundle.mkdir(mode=0o700)
        photo_dir = bundle / "photos"
        photo_dir.mkdir()
        for path in sorted(photos):
            body = request(args.site, args.cookies, path)
            filename = UPLOAD_PATH.fullmatch(path)[1]
            ensure_photo(filename, body)
            (photo_dir / filename).write_bytes(body)
        manifest = {
            "format": 1,
            "document_id": str(uuid.uuid4()),
            "source_document_id": source_id,
            "title": draft["title"],
            "tree": tree,
            "photos": sorted(photos),
        }
        (bundle / "workspace.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        bundle.rename(target)
    print(f"Exported {draft['title']} with {len(photos)} photo(s) to {target}")


def ensure_photo(filename, data):
    extension = Path(filename).suffix.lower()
    valid = {
        ".jpeg": data.startswith(b"\xff\xd8"),
        ".jpg": data.startswith(b"\xff\xd8"),
        ".png": data.startswith(b"\x89PNG\r\n\x1a\n"),
        ".webp": data.startswith(b"RIFF") and data[8:12] == b"WEBP",
    }
    if not valid.get(extension):
        raise ValueError(f"Expected an image but received invalid content for {filename}")


def import_workspace(args):
    bundle = Path(args.bundle)
    manifest = json.loads((bundle / "workspace.json").read_text(encoding="utf-8"))
    if manifest.get("format") != 1:
        raise ValueError("Unknown export format")
    target_id = str(uuid.UUID(manifest["document_id"]))
    tree = workspace_tree(json.dumps(manifest["tree"]))
    if request(args.site, args.cookies, f"/api/drafts/document/{target_id}", missing_ok=True) is not None:
        print(f"Already imported: {args.site}/enter/?workspace={target_id}")
        return

    photos = {}
    for path in manifest["photos"]:
        match = UPLOAD_PATH.fullmatch(path)
        if not match:
            raise ValueError("Invalid photo path in the bundle")
        filename = match[1]
        body = (bundle / "photos" / filename).read_bytes()
        ensure_photo(filename, body)
        photos[path] = body

    locations = {}
    for path, body in photos.items():
        existing = request(args.site, args.cookies, path, missing_ok=True)
        if existing == body:
            locations[path] = args.site + path
            continue
        filename = UPLOAD_PATH.fullmatch(path)[1]
        response = request(args.site, args.cookies, "/api/upload/",
                           "--form", f"file=@-;filename={filename}", data=body)
        location = urljoin(args.site, json.loads(response)["url"])
        destination_path = upload_path(location)
        if urlsplit(location).netloc != urlsplit(args.site).netloc or destination_path is None:
            raise ValueError("Upload returned an unexpected destination photo URL")
        locations[path] = args.site + destination_path

    visit_photos(tree, lambda location, story=False: locations.get(upload_path(location), location))
    payload = {
        "document_id": target_id,
        "doc_type": "enter_workspace",
        "title": manifest["title"],
        "body_md": "",
        "meta": {},
        "details": json.dumps(tree, ensure_ascii=False),
    }
    request(args.site, args.cookies, "/api/drafts/create",
            "--header", "Content-Type: application/json", "--data-binary", "@-",
            data=json.dumps(payload, ensure_ascii=False).encode("utf-8"))
    print(f"Imported: {args.site}/enter/?workspace={target_id}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for action in ("export", "import"):
        command = actions.add_parser(action)
        command.add_argument("--site", required=True, type=origin)
        command.add_argument("--cookies", required=True, type=Path, help="Curl cookie jar for the workspace owner")
        command.add_argument("--bundle", required=True, type=Path)
        if action == "export":
            command.add_argument("--workspace", required=True, help="Workspace UUID from the Enter URL")
    args = parser.parse_args()
    if not args.cookies.is_file():
        parser.error("--cookies must refer to an existing curl cookie jar")
    try:
        (export_workspace if args.action == "export" else import_workspace)(args)
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"Transfer failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
