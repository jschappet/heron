use actix_multipart::Multipart;
use actix_web::{Error, HttpRequest, HttpResponse, Responder, Scope, web};
use futures_util::StreamExt as _;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;
use crate::routes::{register, RoutePath};
use crate::types::method::Method;

use actix_files::NamedFile;
use serde::{Deserialize, Serialize};

mod photos;
mod registry;
use crate::{
    app_state::AppState, middleware::host::HostContext, types::MemberRole,
    validator::{AuthContext, require_role_for_host},
};

const AUDIO_EXTENSIONS: &[&str] = &["m4a", "mp3", "wav", "aac", "mp4", "m4z"];

// The request hostname can differ from the site's database identity on dev aliases.
fn upload_request_origin(request: &HttpRequest) -> Result<reqwest::Url, Error> {
    let authority = crate::dev_sites::request_host(request.headers())
        .and_then(|host| host.parse::<actix_web::http::uri::Authority>().ok())
        .ok_or_else(|| actix_web::error::ErrorBadRequest("Invalid upload host"))?;
    let scheme = request.headers().get("X-Forwarded-Proto")
        .and_then(|value| value.to_str().ok())
        .or_else(|| request.uri().scheme_str())
        .unwrap_or(if request.app_config().secure() { "https" } else { "http" });
    if !matches!(scheme, "http" | "https") || authority.as_str().contains('@') {
        return Err(actix_web::error::ErrorBadRequest("Invalid upload origin"));
    }
    reqwest::Url::parse(&format!("{scheme}://{authority}/"))
        .map_err(|_| actix_web::error::ErrorBadRequest("Invalid upload origin"))
}

// Use the configured public path, but keep the URL on the site that received the upload.
pub(super) fn upload_image_url(mut origin: reqwest::Url, prefix: &str, filename: &str) -> Result<String, Error> {
    let directory = origin.join(prefix.trim())
        .map_err(|_| actix_web::error::ErrorInternalServerError("Invalid upload URL"))?;
    let path = directory.path().trim_matches('/');
    let public_path = if path == "webroot" { "" } else { path.strip_prefix("webroot/").unwrap_or(path) };
    let location = if public_path.is_empty() { format!("/{filename}") } else { format!("/{public_path}/{filename}") };
    origin.set_path(&location);
    Ok(origin.to_string())
}

#[cfg(test)]
mod upload_url_tests {
    use super::{upload_image_url, upload_request_origin};
    use actix_web::test::TestRequest;

    #[test]
    fn upload_urls_stay_on_the_request_site() {
        for hostname in ["mydev.regenerateskagit.org", "my.regenerateskagit.org"] {
            let request = TestRequest::default()
                .insert_header(("Host", "localhost:8582"))
                .insert_header(("X-Forwarded-Host", hostname))
                .insert_header(("X-Forwarded-Proto", "https"))
                .to_http_request();
            let origin = upload_request_origin(&request).unwrap();
            for prefix in [
                "/assets/images/uploads/",
                "./webroot/assets/images/uploads",
                "https://my.regenerateskagit.org/webroot/assets/images/uploads/",
            ] {
                assert_eq!(
                    upload_image_url(origin.clone(), prefix, "photo.png").unwrap(),
                    format!("https://{hostname}/assets/images/uploads/photo.png")
                );
            }
        }
    }
}

async fn upload(
    mut payload: Multipart,
    data: web::Data<AppState>,
    user: AuthContext,
    host: HostContext,
    request: HttpRequest,
) -> Result<impl Responder, Error> {
    require_role_for_host(&user, host.0.id, &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin])?;
    let origin = upload_request_origin(&request)?;
    let config = &data.settings.web_config;
    let dir = Path::new(&config.upload_dir);
    if dir.as_os_str().is_empty() {
        return Err(actix_web::error::ErrorInternalServerError("Uploads are not configured"));
    }
    let mut field = payload.next().await
        .ok_or_else(|| actix_web::error::ErrorBadRequest("No file found"))??;
    let original = field.content_disposition().and_then(|cd| cd.get_filename())
        .unwrap_or("upload.bin").rsplit(['/', '\\']).next().unwrap_or("upload.bin").to_owned();
    let mime = field.content_type().map(|v| v.essence_str()).unwrap_or("application/octet-stream").to_owned();
    let ext = Path::new(&original).extension().and_then(|v| v.to_str())
        .filter(|v| v.len() <= 12 && !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    let id = Uuid::new_v4();
    tokio::fs::create_dir_all(dir).await?;
    let temp = photos::stage(dir)?;
    let mut file = tokio::fs::File::from_std(temp.reopen()?);
    let mut size = 0i64;
    while let Some(chunk) = field.next().await {
        let chunk = chunk?;
        file.write_all(&chunk).await?;
        size += chunk.len() as i64;
    }
    file.flush().await?;
    drop(file);
    let photo = photos::process(temp, ext.to_owned(), mime).await?;
    let filename = format!("{id}.{}", photo.extension);
    let url = upload_image_url(origin.clone(), &config.image_site_path, &filename)?;
    let mut response = json!({"url":url,"id":id});
    let mut conn = data.db_conn()?;
    // Both files are staged in the destination directory. Link without overwriting
    // existing files, then drop the temporary names when this request finishes.
    let target = dir.join(&filename);
    let full = if let Some(preview) = &photo.preview {
        let full_name = photos::full_name(&filename).unwrap();
        response["full_url"] = json!(upload_image_url(origin, &config.image_site_path, &full_name)?);
        let full = dir.join(full_name);
        fs::hard_link(photo.source.path(), &full)?;
        if let Err(error) = fs::hard_link(preview.path(), &target) {
            let _ = fs::remove_file(full);
            return Err(error.into());
        }
        Some(full)
    } else {
        fs::hard_link(photo.source.path(), &target)?;
        None
    };
    if let Err(error) = registry::record(&mut conn, registry::NewUpload {
        id, host: host.0.id, owner: user.user_id, filename: &original,
        path: &filename, mime: &photo.mime, size,
    }) {
        let _ = fs::remove_file(&target);
        if let Some(full) = full { let _ = fs::remove_file(full); }
        return Err(crate::errors::app_error::AppError::from(error).into());
    }
    Ok(HttpResponse::Ok().json(response))
}

// #[post("/api/transcription/upload")]
async fn upload_audio(
    mut payload: Multipart,
    data: web::Data<AppState>,
    //_user: AuthContext,
) -> Result<impl Responder, Error> {
    const MAX_AUDIO_BYTES: u64 = 512 * 1024 * 1024;

    let upload_dir = PathBuf::from(
        data.settings.web_config.upload_dir.clone()
    )
    .join("transcription-inbox");

    tokio::fs::create_dir_all(&upload_dir).await?;

    //let allowed_extensions = ["m4a", "mp3", "wav", "aac", "mp4", "m4z"];
    let mut saved_file = None;

    while let Some(item) = payload.next().await {
        let mut field = match item {
            Ok(field) => field,
            Err(_) => {
                return Ok(HttpResponse::BadRequest()
                    .json(json!({"error": "Invalid multipart upload"})));
            }
        };

        let content_disposition = field.content_disposition().cloned();

        let field_name = content_disposition
            .as_ref()
            .and_then(|cd| cd.get_name());

        // The iPhone Shortcut should send the file in a field named "file".
        if field_name != Some("file") {
            while field.next().await.transpose()?.is_some() {}
            continue;
        }

        let original_filename = content_disposition
            .as_ref()
            .and_then(|cd| cd.get_filename())
            .unwrap_or("recording.m4a");

        let extension = Path::new(original_filename)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("m4a")
            .to_ascii_lowercase();

        if !AUDIO_EXTENSIONS.contains(&extension.as_str()) {
            return Ok(HttpResponse::UnsupportedMediaType()
                .json(json!({
                    "error": "Unsupported audio format",
                    "allowed": AUDIO_EXTENSIONS
                })));
        }

        let id = Uuid::new_v4().to_string();
        let filename = format!("{}.{}", id, extension);
        let final_path = upload_dir.join(&filename);
        let partial_path = upload_dir.join(format!(".{}.part", id));

        let mut file = tokio::fs::File::create(&partial_path).await?;
        let mut total_bytes: u64 = 0;

        while let Some(chunk) = field.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(_) => {
                    let _ = tokio::fs::remove_file(&partial_path).await;

                    return Ok(HttpResponse::BadRequest()
                        .json(json!({"error": "Upload interrupted"})));
                }
            };

            total_bytes += chunk.len() as u64;

            if total_bytes > MAX_AUDIO_BYTES {
                let _ = tokio::fs::remove_file(&partial_path).await;

                return Ok(HttpResponse::PayloadTooLarge()
                    .json(json!({"error": "Audio file is too large"})));
            }

            file.write_all(&chunk).await?;
        }

        file.flush().await?;

        // Atomic rename means the watcher will only see complete files.
        tokio::fs::rename(&partial_path, &final_path).await?;

        saved_file = Some((id, filename, total_bytes));
        break;
    }

    match saved_file {
        Some((id, filename, size)) => {
            println!(
                "Queued transcription file: {} ({} bytes)",
                filename, size
            );

            Ok(HttpResponse::Ok().json(json!({
                "status": "queued",
                "id": id,
                "filename": filename,
                "size": size
            })))
        }

        None => Ok(HttpResponse::BadRequest()
            .json(json!({"error": "No audio file found"}))),
    }
}




fn transcription_dir(data: &web::Data<AppState>) -> PathBuf {
    PathBuf::from(data.settings.web_config.upload_dir.clone())
        .join("transcription-inbox")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains('/')
        && !id.contains('\\')
        && !id.contains("..")
}

#[derive(Serialize)]
struct AudioJob {
    id: String,
    filename: String,
    download_url: String,
}

//#[get("/transcript/audio")]
async fn next_audio(
    data: web::Data<AppState>,
    //_user: AuthContext,
) -> Result<impl Responder, Error> {
    let directory = transcription_dir(&data);
    tokio::fs::create_dir_all(&directory).await?;

    let mut entries = tokio::fs::read_dir(&directory).await?;

    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();

        if !path.is_file() {
            continue;
        }

        let Some(filename) = path.file_name().and_then(|v| v.to_str()) else {
            continue;
        };

        let Some(extension) = Path::new(filename)
            .extension()
            .and_then(|v| v.to_str())
        else {
            continue;
        };

        if !AUDIO_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()) {
            continue;
        }

        // Example:
        // recording.m4a → recording.m4a.processing
        let processing_path = directory.join(format!("{filename}.processing"));

        // Atomic claim. If another worker claimed it first, try the next file.
        if tokio::fs::rename(&path, &processing_path).await.is_err() {
            continue;
        }

        return Ok(HttpResponse::Ok().json(AudioJob {
            id: filename.to_string(),
            filename: filename.to_string(),
            download_url: format!("/transcript/audio/{filename}/file"),
        }));
    }

    Ok(HttpResponse::NoContent().finish())
}

//#[get("/transcript/audio/{id}/file")]
async fn download_audio(
    path: web::Path<String>,
    data: web::Data<AppState>,
    //_user: AuthContext,
) -> Result<NamedFile, Error> {
    let id = path.into_inner();

    if !valid_id(&id) {
        return Err(actix_web::error::ErrorBadRequest("Invalid audio id"));
    }

    let file_path = transcription_dir(&data)
        .join(format!("{id}.processing"));
    log::info!("Attempting to serve audio file: {:?}", file_path);
    Ok(NamedFile::open_async(file_path).await?)
}

#[derive(Deserialize)]
struct TranscriptResult {
    transcript: String,
}

//#[post("/transcript/audio/{id}/result")]
async fn complete_audio(
    path: web::Path<String>,
    body: web::Json<TranscriptResult>,
    data: web::Data<AppState>,
    //_user: AuthContext,
) -> Result<impl Responder, Error> {
    let id = path.into_inner();

    if !valid_id(&id) {
        return Err(actix_web::error::ErrorBadRequest("Invalid audio id"));
    }

    let directory = transcription_dir(&data);
    let processing_path = directory.join(format!("{id}.processing"));

    if tokio::fs::metadata(&processing_path).await.is_err() {
        return Err(actix_web::error::ErrorNotFound(
            "Processing audio file not found",
        ));
    }

    let transcript_dir = directory.join("transcripts");
    tokio::fs::create_dir_all(&transcript_dir).await?;

    let transcript_path = transcript_dir.join(format!("{id}.txt"));
    tokio::fs::write(&transcript_path, body.transcript.as_bytes()).await?;

    // Delete only after the transcript has been saved successfully.
    tokio::fs::remove_file(&processing_path).await?;

    Ok(HttpResponse::Ok().json(json!({
        "status": "completed",
        "id": id
    })))
}


pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
    .service(register(
            "upload",
            Method::POST,
            path.as_str(),
            "",
            upload,
            crate::types::MemberRole::Member,
        ))
    .service(register(
            "upload_audio",
            Method::POST,
            path.as_str(),
            "audio",
            upload_audio,
            crate::types::MemberRole::Public,
        ))
    .service(register(
            "next_audio",
            Method::GET,
            path.as_str(),
            "/transcript/audio",
            next_audio,
            crate::types::MemberRole::Public,
        ))
        .service(register(
            "download_audio",
            Method::GET,
            path.as_str(),
            "/transcript/audio/{id}/file",
            download_audio,
            crate::types::MemberRole::Public,
        ))
        .service(register(
            "complete_audio",
            Method::POST,
            path.as_str(),
            "/transcript/audio/{id}/result",
            complete_audio,
            crate::types::MemberRole::Public,
        ))
    // The old directory-wide cleanup did not account for draft or cross-site references.
    .service(register("upload_list", Method::GET, path.as_str(), "admin", registry::list, MemberRole::Admin))
    .service(register("upload_review", Method::POST, path.as_str(), "admin/{id}/review", registry::review, MemberRole::Admin))
    .service(register("upload_remove", Method::DELETE, path.as_str(), "admin/{id}", registry::remove, MemberRole::Admin))
}
