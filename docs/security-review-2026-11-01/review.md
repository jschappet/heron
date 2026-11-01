# Dependency security review — 2026-11-01

Scope: local working trees of Heron, Workshop, Regenerate Skagit, ReVillage Society, and nested questions_summary and email-sender packages. Read-only npm lockfile audits against the live npm registry; 408 registry package versions from Cargo.lock queried against OSV. Source inspection used to assess exposure. No packages installed, upgrades applied, services contacted with exploit payloads, or emails sent. Existing uncommitted work retained.

## Priority and exposure

1. **Patch Heron’s deployed Rust dependency tree.** actix-http 3.10.0 is affected by CL.TE request smuggling (GHSA-xhj4-vrgc-hr34); fixed at 3.12.1. This handles live traffic. Exploitation requires a proxy that forwards conflicting framing headers and reuses HTTP/1.1 upstream connections; production proxy configuration is unverified. Diesel 2.3.4 is affected by SQLite UTF-8 unsoundness (fixed 2.3.8); update to at least 2.3.10 to cover the additional database-deserialization advisory. SQLite is actually used, but the malicious BLOB-to-text path was not demonstrated. MySQL/PostgreSQL-specific advisories do not apply to this SQLite configuration. Also resolve bytes, time, OpenSSL bindings, Tokio, h2, rand, anyhow and zstd findings in the attached inventory. These matches are not all remotely exploitable: features, target platform, API use and input control matter. Lettre’s Boring TLS advisory does not match the observed native-tls dependency path. h2 0.3 requires an upstream dependency migration to reach the reported 0.4.16 fix. Do not blindly override incompatible major versions.
2. **Update Node on the developer machine and every build/script host.** Observed local runtime: 22.14.0. October 21 security releases include 22.23.4, 24.22.1 and 26.12.1. Use a current patched supported release. Node’s Brotli memory-corruption issue can be reached when a program decompresses attacker-controlled responses, including through HTTP clients, even without a Node web server. The three sites build static dist output; ordinary page visits do not execute Eleventy on the server. Their deploy.site.toml files specify server-side build paths under /home/jimmy/git/sites, so verify Node on that host too. ReVillage also has Netlify configuration; actual active hosting was not verified. No project-level Node pin was found among inspected configuration.
3. **Update ReVillage email-sender before its next campaign.** Locked axios 1.9.0, nodemailer 6.10.1, handlebars 4.7.8 and form-data 4.0.2 have advisories. This script handles API and SMTP credentials and accepts recipient addresses from CSV/API data. Recipient parser issues are more directly relevant than multipart form-data issues: the observed Axios call is GET, not multipart upload. Templates come from local files; critical template-engine labels do not establish remote template execution here. npm proposes Nodemailer 10.3.1, a major upgrade requiring testing. Its --dry-run still sends to TEST_EMAIL, so validation must mock transport or use a local sink.
4. **Refresh site build dependencies and protect build credentials.** Regenerate Skagit and ReVillage have critical LiquidJS matches, but ReVillage config selects Nunjucks for HTML/Markdown; dependency presence alone does not prove use of the vulnerable Liquid path. Markdown, YAML, CSS, image and SVG parsers process repository/content inputs. Malicious contributor content or compromised assets can threaten build availability and potentially build-host files/credentials. Workshop has fewer advisories but still needs markdown-it and PostCSS updates. Avoid npm audit fix --force without reviewing its proposals (ReVillage’s audit even proposes a rimraf downgrade).
5. **Patch development static-file serving.** actix-files 0.6.6 has missing-directory file exposure and empty-Range panic advisories, fixed at 0.6.10. src/main.rs:202 registers these services only under debug_assertions; therefore the observed source limits this finding to debug builds. src/dev_sites.rs:39 passes configured roots into Files::new without verifying their existence first. Keep debug servers private and fail closed for missing directories. Verify deployed binary is a release build.
6. **Bring browser-loaded libraries into the inventory.** ReVillage and Regenerate Skagit load unversioned Marked; additional floating Alpine, D3 and Flickity URLs exist. These are outside npm lockfile audit coverage and can change without a deployment. Pin and preferably self-host reviewed versions. Shared content-editor code does include an HTML tag/attribute/protocol allowlist, so this review does not assert an unsanitized Markdown XSS vulnerability. Browser assets and their transitive CDN imports were not comprehensively advisory-scanned.

## Interpretation and limits

Counts below are npm affected-package entries, including transitive/meta-vulnerabilities, not distinct CVEs or proven attack paths. Rust results contain duplicate GHSA/RUSTSEC aliases and maintenance warnings; do not sum them as independent vulnerabilities. 19 Rust package/version entries matched OSV, including three unmaintained-package warnings and multiple rand versions. No finding establishes a compromise.

Production binary versions, host Node runtime, reverse proxy settings, firewall exposure, native OpenSSL/SQLite/OS packages, container image contents, firmware libraries and deployed assets remain unverified. Local lockfiles are evidence of intended dependency resolution, not proof of currently deployed versions. Source inspection includes existing uncommitted changes. A clean package audit does not cover runtime vulnerabilities, CDN code, or application authorization flaws.

## Recommended sequence

Update Node and email tooling; patch/rebuild/test/redeploy Heron; refresh each site lockfile and verify full builds; pin browser libraries; add recurring dependency checks (npm audit including build dependencies, RustSec/OSV, runtime pins, automated update PRs). Confirm deployed versions after each rollout. No remediation was applied in this review.

Sources: [Node October advisory](https://nodejs.org/en/blog/vulnerability/october-2026-security-releases), [Actix request smuggling](https://github.com/advisories/GHSA-xhj4-vrgc-hr34), [Actix file disclosure](https://github.com/advisories/GHSA-8v2v-wjwg-vx6r). Individual advisory URLs and affected ranges are in the raw audit files and inventory below.

## npm inventory

### heron-questions_summary

{'info': 0, 'low': 0, 'moderate': 0, 'high': 0, 'critical': 0, 'total': 0}


### heron

{'info': 0, 'low': 0, 'moderate': 1, 'high': 0, 'critical': 0, 'total': 1}

- **csv-parse** — moderate; direct: True; proposed fix: `{'name': 'csv-parse', 'version': '7.0.3', 'isSemVerMajor': True}`
  - [node-csv: Prototype replacement still reachable via columns path](https://github.com/advisories/GHSA-8cw4-87c7-c6xx); affected `<7.0.2`

### regen-skagit

{'info': 0, 'low': 0, 'moderate': 2, 'high': 14, 'critical': 1, 'total': 17}

- **@11ty/eleventy-img** — high; direct: True; proposed fix: `{'name': '@11ty/eleventy-img', 'version': '7.1.1', 'isSemVerMajor': True}`
- **@tailwindcss/typography** — moderate; direct: True; proposed fix: `{'name': '@tailwindcss/typography', 'version': '0.5.4', 'isSemVerMajor': True}`
- **brace-expansion** — high; direct: False; proposed fix: `True`
  - [brace-expansion: Zero-step sequence causes process hang and memory exhaustion](https://github.com/advisories/GHSA-f886-m6hf-6m8v); affected `<1.1.13`
  - [brace-expansion: DoS via exponential-time expansion of consecutive non-expanding {} groups](https://github.com/advisories/GHSA-3jxr-9vmj-r5cp); affected `<1.1.16`
  - [brace-expansion: DoS via unbounded expansion length causing an out-of-memory process crash](https://github.com/advisories/GHSA-mh99-v99m-4gvg); affected `<1.1.17`
  - [brace-expansion: DoS via unbounded intermediate arrays, bypassing the CVE-2026-14257 mitigation](https://github.com/advisories/GHSA-rgw5-rvv9-x895); affected `<1.1.18`
  - [brace-expansion: Quadratic-time expansion of the `{a},b}` rewrite causes CPU denial of service](https://github.com/advisories/GHSA-q2hr-2g5m-vwhr); affected `<1.1.21`
  - [brace-expansion: DoS via uncontrolled recursion on nested brace groups causing stack exhaustion](https://github.com/advisories/GHSA-qhr7-859c-m2p7); affected `<1.1.20`
  - [brace-expansion: DoS via uncontrolled recursion in parseCommaParts causing stack exhaustion](https://github.com/advisories/GHSA-6j4f-fj2g-mc7p); affected `<1.1.19`
- **flatted** — high; direct: False; proposed fix: `True`
  - [flatted vulnerable to unbounded recursion DoS in parse() revive phase](https://github.com/advisories/GHSA-25h7-pfq9-p65f); affected `<3.4.0`
  - [Prototype Pollution via parse() in NodeJS flatted](https://github.com/advisories/GHSA-rf6f-7fwh-wjgh); affected `<=3.4.1`
- **image-size** — high; direct: False; proposed fix: `{'name': '@11ty/eleventy-img', 'version': '7.1.1', 'isSemVerMajor': True}`
  - [image-size: JXL and HEIF parsers allow denial of service through infinite loops](https://github.com/advisories/GHSA-5p2g-fcmc-qvqq); affected `>=1.2.0 <=2.0.2`
  - [image-size: ICNS parser allows denial of service through an infinite loop](https://github.com/advisories/GHSA-w3rx-r6r6-pgpr); affected `>=0.6.3 <=2.0.2`
- **js-yaml** — high; direct: False; proposed fix: `True`
  - [JS-YAML: Quadratic-complexity DoS in merge key handling via repeated aliases](https://github.com/advisories/GHSA-h67p-54hq-rp68); affected `<3.15.0`
  - [JS-YAML: Quadratic-complexity DoS in merge key handling via repeated aliases](https://github.com/advisories/GHSA-h67p-54hq-rp68); affected `>=4.0.0 <=4.1.1`
  - [js-yaml: YAML merge-key chains can force quadratic CPU consumption](https://github.com/advisories/GHSA-52cp-r559-cp3m); affected `>=4.0.0 <4.3.0`
  - [js-yaml: YAML merge-key chains can force quadratic CPU consumption](https://github.com/advisories/GHSA-52cp-r559-cp3m); affected `>=3.0.0 <3.15.0`
  - [JS-YAML: Quadratic CPU consumption in !!omap resolution (3.x and 4.x) — CVE-2026-59870 fix not backported](https://github.com/advisories/GHSA-5p4m-2wfm-xmqj); affected `>=3.0.0 <3.15.1`
  - [JS-YAML: Quadratic CPU consumption in !!omap resolution (3.x and 4.x) — CVE-2026-59870 fix not backported](https://github.com/advisories/GHSA-5p4m-2wfm-xmqj); affected `>=4.0.0 <4.3.1`
  - [js-yaml: maxTotalMergeKeys does not limit CPU use for empty merge sources](https://github.com/advisories/GHSA-2883-xcg3-v3hh); affected `>=3.0.0 <3.15.2`
  - [js-yaml: maxTotalMergeKeys does not limit CPU use for empty merge sources](https://github.com/advisories/GHSA-2883-xcg3-v3hh); affected `>=4.0.0 <4.3.2`
- **linkify-it** — high; direct: False; proposed fix: `True`
  - [LinkifyIt#match scan loop has quadratic algorithmic complexity](https://github.com/advisories/GHSA-22p9-wv53-3rq4); affected `<=5.0.0`
  - [linkify-it: Quadratic-complexity DoS via the `mailto:` validator scan-loop on attacker text](https://github.com/advisories/GHSA-v245-v573-v5vm); affected `<=5.0.1`
- **liquidjs** — critical; direct: False; proposed fix: `True`
  - [liquidjs has a path traversal fallback vulnerability](https://github.com/advisories/GHSA-wmfp-5q7x-987x); affected `<10.25.0`
  - [LiquidJS: memoryLimit Bypass through Negative Range Values Leads to Process Crash](https://github.com/advisories/GHSA-9r5m-9576-7f6x); affected `<=10.24.0`
  - [LiquidJS: `renderFile()` / `parseFile()` bypass configured `root` and allow arbitrary file read](https://github.com/advisories/GHSA-v273-448j-v4qj); affected `<=10.25.4`
  - [LiquidJS: ownPropertyOnly bypass via sort_natural filter — prototype property information disclosure through sorting side-channel](https://github.com/advisories/GHSA-rv5g-f82m-qrvv); affected `<=10.25.3`
  - [LiquidJS Has Memory Limit Bypass via Quadratic Amplification in `replace` Filter](https://github.com/advisories/GHSA-mmg9-6m6j-jqqx); affected `<=10.25.2`
  - [LiquidJS: Root restriction bypass for partial and layout loading through symlinked templates](https://github.com/advisories/GHSA-56p5-8mhr-2fph); affected `<=10.25.2`
  - [liquidjs has a Denial of Service via circular block reference in layout](https://github.com/advisories/GHSA-4rc3-7j7w-m548); affected `<10.25.7`
  - [LiquidJS is Vulnerable to Remote Code Execution](https://github.com/advisories/GHSA-gf2q-c269-pqgc); affected `<10.26.0`
  - [LiquidJS Vulnerable to ReDoS via Quadratic Backtracking in `strip_html` Filter Regex](https://github.com/advisories/GHSA-r7g9-xpmj-5fcq); affected `<10.26.0`
  - [LiquidJS: `pop` filter bypasses `memoryLimit` accounting that its array-filter siblings enforce](https://github.com/advisories/GHSA-g357-x5c3-c72p); affected `<=10.27.0`
  - [LiquidJS: Uncontrolled Resource Consumption in `join` filter allows template authors to bypass `memoryLimit` and crash the process](https://github.com/advisories/GHSA-4r6h-5v86-94p3); affected `<=10.27.1`
  - [LiquidJS: ownPropertyOnly bypass for inherited array indices in first/last/join/reverse/slice/compact, `.first`/`.last`, negative index, and for-loop iteration](https://github.com/advisories/GHSA-fwxr-j5w2-587m); affected `<=10.27.1`
  - [LiquidJS's `{% render %}` tag silently bypasses per-render `ownPropertyOnly:true` via `Context.spawn()`](https://github.com/advisories/GHSA-9x9p-qf8f-mvjg); affected `<10.26.0`
  - [LiquidJS has a renderLimit DoS guard bypass via empty `{% for %}` body](https://github.com/advisories/GHSA-8xx9-69p8-7jp3); affected `<10.26.0`
  - [LiquidJS's strip_html filter bypass via newline characters in HTML tags enables XSS](https://github.com/advisories/GHSA-2qv6-9wx5-cwv4); affected `<10.26.0`
  - [LiquidJS has a memory and render limit bypass via unbounded width padding in `date` filter (strftime)](https://github.com/advisories/GHSA-hh27-hf48-9f5q); affected `<=10.25.7`
  - [LiquidJS has Exponential Memory Amplification through its replace_first Filter $& Pattern](https://github.com/advisories/GHSA-6q5m-63h6-5x4v); affected `<10.25.1`
- **markdown-it** — high; direct: False; proposed fix: `True`
  - [markdown-it is has a Regular Expression Denial of Service (ReDoS)](https://github.com/advisories/GHSA-38c4-r59v-3vqw); affected `>=13.0.0 <14.1.1`
  - [markdown-it: Quadratic complexity DoS in smartquotes rule via replaceAt string operations](https://github.com/advisories/GHSA-6v5v-wf23-fmfq); affected `<=14.1.1`
  - [markdown-it: Quadratic complexity in smartquotes with unmatched closing quotes](https://github.com/advisories/GHSA-r7fv-28h4-cvq7); affected `<14.3.2`
  - [markdown-it: Quadratic-time denial of service in inline HTML parsing with html enabled](https://github.com/advisories/GHSA-vfgh-jcmw-g37q); affected `<14.3.3`
  - [markdown-it: Quadratic-time rendering of a single multi-line link reference definition with default options (regression since 14.0)](https://github.com/advisories/GHSA-gfr2-rv44-r23c); affected `>=14.1.0 <14.3.3`
  - [markdown-it linkify: true has two quadratic paths, so a few hundred KB of markdown blocks the event loop for tens of seconds](https://github.com/advisories/GHSA-253c-mchw-3w2r); affected `<14.3.1`
- **minimatch** — high; direct: False; proposed fix: `True`
  - [minimatch has a ReDoS via repeated wildcards with non-matching literal in pattern](https://github.com/advisories/GHSA-3ppc-4f35-3m26); affected `<3.1.3`
  - [minimatch has ReDoS: matchOne() combinatorial backtracking via multiple non-adjacent GLOBSTAR segments](https://github.com/advisories/GHSA-7r86-cg39-jmmj); affected `<3.1.3`
  - [minimatch ReDoS: nested *() extglobs generate catastrophically backtracking regular expressions](https://github.com/advisories/GHSA-23c5-xmqv-rm74); affected `<3.1.4`
  - [minimatch has potential denial of service via globparts amplification](https://github.com/advisories/GHSA-g3hv-75wg-m249); affected `<11.0.1`
- **nanoid** — high; direct: False; proposed fix: `True`
  - [nanoid: non-secure generators can loop indefinitely with negative size](https://github.com/advisories/GHSA-28wg-ghj8-5hjv); affected `<3.3.16`
  - [nanoid: custom generators can loop indefinitely when size is zero](https://github.com/advisories/GHSA-2v37-7h3g-55p8); affected `<3.3.18`
  - [nanoid: Integer Overflow or Wraparound](https://github.com/advisories/GHSA-xwg4-73v4-xw9w); affected `<3.3.12`
- **picomatch** — high; direct: False; proposed fix: `True`
  - [Picomatch: Method Injection in POSIX Character Classes causes incorrect Glob Matching](https://github.com/advisories/GHSA-3v7f-55p6-f55p); affected `<2.3.2`
  - [Picomatch: Method Injection in POSIX Character Classes causes incorrect Glob Matching](https://github.com/advisories/GHSA-3v7f-55p6-f55p); affected `>=4.0.0 <4.0.4`
  - [Picomatch has a ReDoS vulnerability via extglob quantifiers](https://github.com/advisories/GHSA-c2c7-rcm5-vvqj); affected `<2.3.2`
  - [Picomatch has a ReDoS vulnerability via extglob quantifiers](https://github.com/advisories/GHSA-c2c7-rcm5-vvqj); affected `>=4.0.0 <4.0.4`
- **postcss** — high; direct: True; proposed fix: `True`
  - [PostCSS has XSS via Unescaped </style> in its CSS Stringify Output](https://github.com/advisories/GHSA-qx2v-qp2m-jg93); affected `<8.5.10`
  - [PostCSS: Arbitrary file read and information disclosure via attacker-controlled sourceMappingURL in CSS comments](https://github.com/advisories/GHSA-6g55-p6wh-862q); affected `<=8.5.11`
  - [PostCSS: incomplete fix of GHSA-6g55-p6wh-862q — attacker-controlled sourceMappingURL reads arbitrary .map files when `from` is unset](https://github.com/advisories/GHSA-fxqj-rqcc-2cmp); affected `<=8.5.22`
  - [PostCSS: Path Traversal in Previous Source Map Auto-Loading (sourceMappingURL) leads to Arbitrary .map File Disclosure](https://github.com/advisories/GHSA-r28c-9q8g-f849); affected `<=8.5.17`
- **postcss-selector-parser** — moderate; direct: False; proposed fix: `{'name': '@tailwindcss/typography', 'version': '0.5.4', 'isSemVerMajor': True}`
  - [PostCSS: Quadratic complexity in flat selector parsing allows CPU exhaustion](https://github.com/advisories/GHSA-rj75-hqrm-r3gf); affected `<6.1.5`
- **sharp** — high; direct: False; proposed fix: `{'name': '@11ty/eleventy-img', 'version': '7.1.1', 'isSemVerMajor': True}`
  - [sharp inherited vulnerabilities in libvips: CVE-2026-33327, CVE-2026-33328, CVE-2026-35590, CVE-2026-35591](https://github.com/advisories/GHSA-f88m-g3jw-g9cj); affected `<0.35.0`
  - [sharp: Vulnerabilities in libheif: GHSA-g89c-p67h-r497 and GHSA-2jg2-4ch7-h545](https://github.com/advisories/GHSA-rgj7-g3m4-5g8c); affected `<0.35.4`
  - [sharp : Vulnerability in librsvg dependency CVE-2026-96889](https://github.com/advisories/GHSA-wq5f-xc86-pv6w); affected `<0.35.5`
- **source-map-js** — high; direct: False; proposed fix: `True`
  - [source-map-js allows event-loop denial of service through indexed source-map section offsets](https://github.com/advisories/GHSA-68fv-2mgg-jv7q); affected `>=1.0.0 <1.2.2`
- **ws** — high; direct: False; proposed fix: `True`
  - [ws: Uninitialized memory disclosure](https://github.com/advisories/GHSA-58qx-3vcg-4xpx); affected `>=8.0.0 <8.20.1`
  - [ws: Memory exhaustion DoS from tiny fragments and data chunks](https://github.com/advisories/GHSA-96hv-2xvq-fx4p); affected `>=8.0.0 <8.21.0`

### revillage-society-email-sender

{'info': 0, 'low': 0, 'moderate': 1, 'high': 5, 'critical': 2, 'total': 8}

- **axios** — high; direct: True; proposed fix: `True`
  - [Axios is vulnerable to DoS attack through lack of data size check](https://github.com/advisories/GHSA-4hjh-wcwx-xvwj); affected `>=1.0.0 <1.12.0`
  - [Axios has a NO_PROXY Hostname Normalization Bypass that Leads to SSRF](https://github.com/advisories/GHSA-3p68-rc4w-qgx5); affected `>=1.0.0 <1.15.0`
  - [Axios: Authentication Bypass via Prototype Pollution Gadget in `validateStatus` Merge Strategy](https://github.com/advisories/GHSA-w9j2-pvgh-6h63); affected `>=1.0.0 <1.15.1`
  - [Axios: Incomplete Fix for CVE-2025-62718 — NO_PROXY Protection Bypassed via RFC 1122 Loopback Subnet (127.0.0.0/8) in Axios 1.15.0](https://github.com/advisories/GHSA-pmwg-cvhr-8vh7); affected `>=1.0.0 <1.15.1`
  - [Axios: Invisible JSON Response Tampering via Prototype Pollution Gadget in `parseReviver`](https://github.com/advisories/GHSA-3w6x-2g7m-8v23); affected `>=1.0.0 <1.15.2`
  - [Axios: Null Byte Injection via Reverse-Encoding in AxiosURLSearchParams](https://github.com/advisories/GHSA-xhjh-pmcv-23jw); affected `>=1.0.0 <1.15.1`
  - [Axios: CRLF Injection in multipart/form-data body via unsanitized blob.type in formDataToStream](https://github.com/advisories/GHSA-445q-vr5w-6q77); affected `>=1.0.0 <1.15.1`
  - [Axios: no_proxy bypass via IP alias allows SSRF](https://github.com/advisories/GHSA-m7pr-hjqh-92cm); affected `>=1.0.0 <1.15.1`
  - [Axios' HTTP adapter-streamed uploads bypass maxBodyLength when maxRedirects: 0](https://github.com/advisories/GHSA-5c9x-8gcm-mpgx); affected `>=1.0.0 <1.15.1`
  - [Axios: HTTP adapter streamed responses bypass maxContentLength](https://github.com/advisories/GHSA-vf2m-468p-8v99); affected `>=1.0.0 <1.15.1`
  - [Axios: Prototype Pollution Gadgets - Response Tampering, Data Exfiltration, and Request Hijacking](https://github.com/advisories/GHSA-pf86-5x62-jrwf); affected `>=1.0.0 <1.15.1`
  - [Axios: Header Injection via Prototype Pollution](https://github.com/advisories/GHSA-6chq-wfr3-2hj9); affected `>=1.0.0 <1.15.1`
  - [Axios: XSRF Token Cross-Origin Leakage via Prototype Pollution Gadget in `withXSRFToken` Boolean Coercion](https://github.com/advisories/GHSA-xx6v-rp6x-q39c); affected `>=1.0.0 <1.15.1`
  - [Axios is Vulnerable to Denial of Service via __proto__ Key in mergeConfig](https://github.com/advisories/GHSA-43fc-jf86-j433); affected `>=1.0.0 <=1.13.4`
  - [Axios has prototype pollution read-side gadgets in HTTP adapter that allow credential injection and request hijacking](https://github.com/advisories/GHSA-q8qp-cvcw-x6jj); affected `>=1.0.0 <1.15.2`
  - [Axios has Unrestricted Cloud Metadata Exfiltration via Header Injection Chain](https://github.com/advisories/GHSA-fvcv-3m26-pcqx); affected `>=1.0.0 <1.15.0`
  - [Axios: unbounded recursion in toFormData causes DoS via deeply nested request data](https://github.com/advisories/GHSA-62hf-57xw-28j9); affected `>=1.0.0 <1.15.1`
  - [Axios: Regular Expression Denial of Service (ReDoS) via Cookie Name Injection](https://github.com/advisories/GHSA-hfxv-24rg-xrqf); affected `>=1.0.0 <1.16.0`
  - [Allocation of Resources Without Limits or Throttling in Axios](https://github.com/advisories/GHSA-777c-7fjr-54vf); affected `>=1.7.0 <1.16.0`
  - [Axios: Proxy-Authorization Credential Leak to Origin Server Across HTTP-to-HTTPS Redirect in Axios Node.js HTTP Adapter](https://github.com/advisories/GHSA-p92q-9vqr-4j8v); affected `>=1.0.0 <1.16.0`
  - [Axios: Proxy-Authorization header leaks to redirect target when proxy is re-evaluated to direct connection](https://github.com/advisories/GHSA-j5f8-grm9-p9fc); affected `>=1.0.0 <1.16.0`
  - [axios Vulnerable to Credential Theft and Response Hijacking via Prototype Pollution Gadget in Config Merge](https://github.com/advisories/GHSA-3g43-6gmg-66jw); affected `>=1.0.0 <1.15.2`
  - [axios Vulnerable to Full Man-in-the-Middle via Prototype Pollution Gadget in `config.proxy`](https://github.com/advisories/GHSA-35jp-ww65-95wh); affected `>=1.0.0 <1.16.0`
  - [axios has DoS & Header Injection via Prototype Pollution Read-Side Gadgets in axios merge functions](https://github.com/advisories/GHSA-898c-q2cr-xwhg); affected `>=1.0.0 <1.16.0`
  - [Axios: Prototype pollution gadgets can alter axios request construction](https://github.com/advisories/GHSA-mmx7-hfxf-jppx); affected `>=1.0.0 <1.18.0`
  - [Axios: Deep formToJSON Key Recursion Can Cause Denial of Service](https://github.com/advisories/GHSA-pmv8-rq9r-6j72); affected `>=1.0.0 <1.18.0`
  - [Axios: Nested axios option objects can consume polluted prototype values](https://github.com/advisories/GHSA-7q8q-rj6j-mhjq); affected `>=1.0.0 <1.18.0`
  - [Axios: Fetch adapter `ReadableStream` uploads bypass `maxBodyLength`](https://github.com/advisories/GHSA-jqh4-m9w3-8hp9); affected `>=1.7.0 <1.18.0`
  - [Axios: Excessive recursion in formDataToJSON can cause denial of service](https://github.com/advisories/GHSA-42h9-826w-cgv3); affected `>=1.0.0 <1.18.0`
  - [Axios: Prototype pollution gadget in fetch adapter can alter outbound requests](https://github.com/advisories/GHSA-vh66-26gq-q6x8); affected `>=1.7.0 <1.20.0`
  - [Axios: Prototype-Pollution Gadget in the Default Instance Allows Inherited Object.prototype.method to Override HTTP Method](https://github.com/advisories/GHSA-9fr6-4gfg-395g); affected `>=1.0.0 <1.20.0`
  - [Axios: Header Injection via Inherited headers After Minimal Interceptor](https://github.com/advisories/GHSA-j8rh-479h-cp32); affected `>=1.0.0 <1.20.0`
- **brace-expansion** — high; direct: False; proposed fix: `True`
  - [brace-expansion Regular Expression Denial of Service vulnerability](https://github.com/advisories/GHSA-v6h2-p8h4-qcjw); affected `>=2.0.0 <=2.0.1`
  - [brace-expansion: Zero-step sequence causes process hang and memory exhaustion](https://github.com/advisories/GHSA-f886-m6hf-6m8v); affected `>=2.0.0 <2.0.3`
  - [brace-expansion: DoS via exponential-time expansion of consecutive non-expanding {} groups](https://github.com/advisories/GHSA-3jxr-9vmj-r5cp); affected `>=2.0.0 <2.1.2`
  - [brace-expansion: DoS via unbounded expansion length causing an out-of-memory process crash](https://github.com/advisories/GHSA-mh99-v99m-4gvg); affected `>=2.0.0 <2.1.3`
  - [brace-expansion: DoS via unbounded intermediate arrays, bypassing the CVE-2026-14257 mitigation](https://github.com/advisories/GHSA-rgw5-rvv9-x895); affected `>=2.0.0 <2.1.4`
  - [brace-expansion: Quadratic-time expansion of the `{a},b}` rewrite causes CPU denial of service](https://github.com/advisories/GHSA-q2hr-2g5m-vwhr); affected `>=2.0.0 <2.1.7`
  - [brace-expansion: DoS via uncontrolled recursion on nested brace groups causing stack exhaustion](https://github.com/advisories/GHSA-qhr7-859c-m2p7); affected `>=2.0.0 <2.1.6`
  - [brace-expansion: DoS via uncontrolled recursion in parseCommaParts causing stack exhaustion](https://github.com/advisories/GHSA-6j4f-fj2g-mc7p); affected `>=2.0.0 <2.1.5`
- **follow-redirects** — moderate; direct: False; proposed fix: `True`
  - [follow-redirects leaks Custom Authentication Headers to Cross-Domain Redirect Targets](https://github.com/advisories/GHSA-r4q5-vmmm-2653); affected `<=1.15.11`
- **form-data** — critical; direct: False; proposed fix: `True`
  - [form-data uses unsafe random function in form-data for choosing boundary](https://github.com/advisories/GHSA-fjxv-7rqg-78g4); affected `>=4.0.0 <4.0.4`
  - [form-data: CRLF injection in form-data via unescaped multipart field names and filenames](https://github.com/advisories/GHSA-hmw2-7cc7-3qxx); affected `>=4.0.0 <4.0.6`
- **glob** — high; direct: False; proposed fix: `True`
  - [glob CLI: Command injection via -c/--cmd executes matches with shell:true](https://github.com/advisories/GHSA-5j98-mcp5-4vw2); affected `>=11.0.0 <11.1.0`
  - [Glob: AbortSignal cancellation bypass allows post-timeout filesystem traversal](https://github.com/advisories/GHSA-3g3m-2fjr-6pw4); affected `>=9.0.0 <=14.0.1`
- **handlebars** — critical; direct: False; proposed fix: `True`
  - [Handlebars.js has JavaScript Injection via AST Type Confusion by tampering @partial-block](https://github.com/advisories/GHSA-3mfm-83xf-c92r); affected `>=4.0.0 <=4.7.8`
  - [Handlebars.js has JavaScript Injection via AST Type Confusion](https://github.com/advisories/GHSA-2w6w-674q-4c4q); affected `>=4.0.0 <=4.7.8`
  - [Handlebars.js has Prototype Pollution Leading to XSS through Partial Template Injection](https://github.com/advisories/GHSA-2qvq-rjwj-gvw9); affected `>=4.0.0 <4.7.9`
  - [Handlebars.js has a Prototype Method Access Control Gap via Missing __lookupSetter__ Blocklist Entry](https://github.com/advisories/GHSA-7rx3-28cr-v5wh); affected `>=4.6.0 <=4.7.8`
  - [Handlebars.js has a Property Access Validation Bypass in container.lookup](https://github.com/advisories/GHSA-442j-39wm-28r2); affected `>=4.0.0 <=4.7.8`
  - [Handlebars.js has JavaScript Injection via AST Type Confusion when passing an object as dynamic partial](https://github.com/advisories/GHSA-xhpv-hc6g-r9c6); affected `>=4.0.0 <=4.7.8`
  - [Handlebars.js has Denial of Service via Malformed Decorator Syntax in Template Compilation](https://github.com/advisories/GHSA-9cx6-37pm-9jff); affected `>=4.0.0 <=4.7.8`
  - [Handlebars.js has JavaScript Injection in CLI Precompiler via Unescaped Names and Options](https://github.com/advisories/GHSA-xjpj-3mr7-gcpf); affected `>=4.0.0 <=4.7.8`
  - [Handlebars: JavaScript Injection via Unsafe Inline Embedding of Precompiled Templates](https://github.com/advisories/GHSA-xw65-4hp5-5hc7); affected `>=4.0.0 <=4.7.9`
  - [Handlebars: JavaScript Injection via AST Type Confusion in compile (bypass of CVE-2026-33937)](https://github.com/advisories/GHSA-8r5x-fm3f-whwj); affected `>=4.0.0 <=4.7.9`
  - [Handlebars: JavaScript Injection via Own Property Check Bypass](https://github.com/advisories/GHSA-p8wg-vrv2-v86f); affected `>=3.0.0 <=4.7.9`
- **minimatch** — high; direct: False; proposed fix: `True`
  - [minimatch has a ReDoS via repeated wildcards with non-matching literal in pattern](https://github.com/advisories/GHSA-3ppc-4f35-3m26); affected `>=10.0.0 <10.2.1`
  - [minimatch has ReDoS: matchOne() combinatorial backtracking via multiple non-adjacent GLOBSTAR segments](https://github.com/advisories/GHSA-7r86-cg39-jmmj); affected `>=10.0.0 <10.2.3`
  - [minimatch ReDoS: nested *() extglobs generate catastrophically backtracking regular expressions](https://github.com/advisories/GHSA-23c5-xmqv-rm74); affected `>=10.0.0 <10.2.3`
  - [minimatch has potential denial of service via globparts amplification](https://github.com/advisories/GHSA-g3hv-75wg-m249); affected `<11.0.1`
- **nodemailer** — high; direct: True; proposed fix: `{'name': 'nodemailer', 'version': '10.3.1', 'isSemVerMajor': True}`
  - [Nodemailer: Email to an unintended domain can occur due to Interpretation Conflict](https://github.com/advisories/GHSA-mm7p-fcc7-pg87); affected `<7.0.7`
  - [Nodemailer has SMTP command injection due to unsanitized `envelope.size` parameter](https://github.com/advisories/GHSA-c7w3-x93f-qmm8); affected `<8.0.4`
  - [Nodemailer Vulnerable to SMTP Command Injection via CRLF in Transport name Option (EHLO/HELO) ](https://github.com/advisories/GHSA-vvjj-xcjg-gr5g); affected `<=8.0.4`
  - [Nodemailer: CRLF injection in Nodemailer List-* header comments allows arbitrary message header injection](https://github.com/advisories/GHSA-268h-hp4c-crq3); affected `<=8.0.8`
  - [Nodemailer jsonTransport bypasses disableFileAccess and disableUrlAccess during message normalization](https://github.com/advisories/GHSA-wqvq-jvpq-h66f); affected `<=8.0.8`
  - [Nodemailer’s addressparser is vulnerable to DoS caused by recursive calls](https://github.com/advisories/GHSA-rcmh-qjqh-p98v); affected `>=3.0.0 <=7.0.10`
  - [Nodemailer: Message-level raw option bypasses disableFileAccess/disableUrlAccess, enabling arbitrary file read and full-response SSRF in the delivered message](https://github.com/advisories/GHSA-p6gq-j5cr-w38f); affected `<=9.0.0`
  - [Nodemailer: resolveContent() on a MailMessage bypasses disableFileAccess/disableUrlAccess when called with the legacy signature](https://github.com/advisories/GHSA-8m3c-c648-2xjj); affected `<=9.1.0`
  - [Nodemailer: IDN/Punycode domain allow-list bypass leads to email delivery to an attacker-controlled domain](https://github.com/advisories/GHSA-wmmp-3585-3rmp); affected `<9.1.0`
  - [Nodemailer: Quadratic (O(n²)) time complexity in addressparser allows remote denial of service via a crafted address list](https://github.com/advisories/GHSA-2x7j-588g-ccc2); affected `<9.1.0`
  - [Nodemailer: Recipient-domain validation bypass via RFC 5322 comment mis-parsing leads to email delivery to an attacker-controlled domain](https://github.com/advisories/GHSA-cc9r-2j5m-2m83); affected `>=6.9.16 <9.1.0`
  - [Nodemailer: Process-global DNS cache reuses TLS `servername` across transports, enabling cross-tenant SMTP credential disclosure](https://github.com/advisories/GHSA-6vj9-mwq6-2f5v); affected `>=5.0.0 <10.0.2`
  - [Nodemailer: Nested structured recipient arrays bypass the parser depth limit and cause stack exhaustion DoS](https://github.com/advisories/GHSA-8vvx-rff5-p5rq); affected `<10.0.2`
  - [Nodemailer: Quadratic backtracking in the addressparser free-text fallback allows remote denial of service](https://github.com/advisories/GHSA-v53p-9fqp-m79j); affected `<=10.0.5`
  - [Nodemailer: Improper TLS Certificate Validation in OAuth2 Token Fetch Enables Credential Interception](https://github.com/advisories/GHSA-r7g4-qg5f-qqm2); affected `<=8.0.7`
  - [Nodemailer: Quadratic (O(n^2)) DKIM header unfolding lets a large folded header cause remote denial of service during signing](https://github.com/advisories/GHSA-39m8-27wv-hr27); affected `>=3.0.0 <=10.0.9`
  - [Nodemailer: A nested comment ends early in addressparser, releasing the rest of the comment as a recipient](https://github.com/advisories/GHSA-8c8m-p3m8-cjg8); affected `>=3.0.0 <10.1.4`
  - [Nodemailer: A ";" inside a quoted string or comment ends an address group early in addressparser, turning display text into a recipient](https://github.com/advisories/GHSA-m943-m63m-w62w); affected `>=3.0.0 <10.1.4`
  - [Nodemailer: A ">" inside a quoted local part ends an angle-addr early in addressparser, delivering to a domain the header does not name](https://github.com/advisories/GHSA-85x2-q946-cp5h); affected `>=3.0.0 <10.1.4`
  - [Nodemailer: Quadratic backtracking in SMTP AUTH mechanism detection regexes allows pre-auth remote denial of service](https://github.com/advisories/GHSA-4ffr-jq9g-5ffx); affected `>=3.0.0 <=10.0.12`
  - [Nodemailer: RFC 5322 comment inside an angle-bracket address is never stripped](https://github.com/advisories/GHSA-g73g-hqqh-jr95); affected `>=3.0.0 <=10.0.12`
  - [Nodemailer: Quadratic (O(n^2)) SMTP client reply parsing lets a malicious server or MITM cause a pre-auth remote denial of service](https://github.com/advisories/GHSA-4g23-2xm8-66gc); affected `>=3.0.0 <=10.0.9`

### revillage-society

{'info': 0, 'low': 0, 'moderate': 4, 'high': 14, 'critical': 2, 'total': 20}

- **@isaacs/brace-expansion** — high; direct: False; proposed fix: `True`
  - [@isaacs/brace-expansion has Uncontrolled Resource Consumption](https://github.com/advisories/GHSA-7h2j-956f-4vf2); affected `<=5.0.0`
- **@xmldom/xmldom** — high; direct: False; proposed fix: `True`
  - [xmldom: XML injection via unsafe CDATA serialization allows attacker-controlled markup insertion](https://github.com/advisories/GHSA-wh4c-j3r5-mjhp); affected `<0.8.12`
  - [xmldom: Uncontrolled recursion in XML serialization leads to DoS](https://github.com/advisories/GHSA-2v35-w6hq-6mfw); affected `<0.8.13`
  - [xmldom has XML injection through unvalidated DocumentType serialization](https://github.com/advisories/GHSA-f6ww-3ggp-fr8h); affected `<0.8.13`
  - [xmldom has XML node injection through unvalidated processing instruction serialization](https://github.com/advisories/GHSA-x6wf-f3px-wcqx); affected `<0.8.13`
  - [xmldom has XML node injection through unvalidated comment serialization](https://github.com/advisories/GHSA-j759-j44w-7fr8); affected `<0.8.13`
  - [xmldom: XML fragment injection via invalid EntityReference.nodeName during requireWellFormed serialization](https://github.com/advisories/GHSA-6gmq-8vp8-gcm6); affected `>=0.7.0 <=0.8.14`
  - [xmldom: Element name injection via createElement() bypasses requireWellFormed](https://github.com/advisories/GHSA-w2rr-34g9-rvrj); affected `>=0.7.0 <=0.8.13`
  - [xmldom: Attribute name injection via setAttribute() bypasses requireWellFormed](https://github.com/advisories/GHSA-4w3w-2rp5-g8jm); affected `>=0.7.0 <=0.8.13`
  - [xmldom: Processing Instruction Target Injection Bypasses requireWellFormed](https://github.com/advisories/GHSA-c7q8-3ch8-vqpv); affected `>=0.7.0 <=0.8.14`
  - [xmldom: DocType `name` Injection Bypasses requireWellFormed](https://github.com/advisories/GHSA-27p8-2357-5qqv); affected `>=0.7.0 <=0.8.14`
  - [xmldom: Parser silently accepts a not-well-formed end tag whose name is followed by a line break and trailing content](https://github.com/advisories/GHSA-6h8r-xr42-gp59); affected `>=0.7.0 <=0.8.14`
  - [xmldom: Quadratic-time attribute deduplication](https://github.com/advisories/GHSA-8344-3jmq-59r6); affected `>=0.7.0 <=0.8.14`
  - [xmldom: End-tag Whitespace-Trim Regex ReDoS — quadratic backtracking in the 0.8.x end-tag parser](https://github.com/advisories/GHSA-x4fp-j954-r2f4); affected `>=0.7.0 <=0.8.14`
  - [xmldom: Quadratic-memory consumption](https://github.com/advisories/GHSA-965w-775f-mr7g); affected `>=0.7.0 <=0.8.14`
  - [xmldom: Quadratic-time parsing via the malformed-input recovery path — `parseElementStartPart` re-scan and `normalize()` adjacent-text merge](https://github.com/advisories/GHSA-93r5-fhx6-vmg9); affected `>=0.7.0 <=0.8.14`
- **brace-expansion** — high; direct: False; proposed fix: `True`
  - [brace-expansion: Zero-step sequence causes process hang and memory exhaustion](https://github.com/advisories/GHSA-f886-m6hf-6m8v); affected `<1.1.13`
  - [brace-expansion: DoS via exponential-time expansion of consecutive non-expanding {} groups](https://github.com/advisories/GHSA-3jxr-9vmj-r5cp); affected `<1.1.16`
  - [brace-expansion: DoS via unbounded expansion length causing an out-of-memory process crash](https://github.com/advisories/GHSA-mh99-v99m-4gvg); affected `<1.1.17`
  - [brace-expansion: DoS via unbounded intermediate arrays, bypassing the CVE-2026-14257 mitigation](https://github.com/advisories/GHSA-rgw5-rvv9-x895); affected `<1.1.18`
  - [brace-expansion: Quadratic-time expansion of the `{a},b}` rewrite causes CPU denial of service](https://github.com/advisories/GHSA-q2hr-2g5m-vwhr); affected `<1.1.21`
  - [brace-expansion: DoS via uncontrolled recursion on nested brace groups causing stack exhaustion](https://github.com/advisories/GHSA-qhr7-859c-m2p7); affected `<1.1.20`
  - [brace-expansion: DoS via uncontrolled recursion in parseCommaParts causing stack exhaustion](https://github.com/advisories/GHSA-6j4f-fj2g-mc7p); affected `<1.1.19`
- **eleventy-plugin-svg-sprite** — moderate; direct: True; proposed fix: `{'name': 'eleventy-plugin-svg-sprite', 'version': '2.4.1', 'isSemVerMajor': True}`
- **glob** — moderate; direct: False; proposed fix: `{'name': 'rimraf', 'version': '4.1.4', 'isSemVerMajor': True}`
  - [Glob: AbortSignal cancellation bypass allows post-timeout filesystem traversal](https://github.com/advisories/GHSA-3g3m-2fjr-6pw4); affected `>=9.0.0 <=14.0.1`
- **js-yaml** — high; direct: False; proposed fix: `True`
  - [JS-YAML: Quadratic-complexity DoS in merge key handling via repeated aliases](https://github.com/advisories/GHSA-h67p-54hq-rp68); affected `<3.15.0`
  - [JS-YAML: Quadratic-complexity DoS in merge key handling via repeated aliases](https://github.com/advisories/GHSA-h67p-54hq-rp68); affected `>=4.0.0 <=4.1.1`
  - [js-yaml: YAML merge-key chains can force quadratic CPU consumption](https://github.com/advisories/GHSA-52cp-r559-cp3m); affected `>=4.0.0 <4.3.0`
  - [js-yaml: YAML merge-key chains can force quadratic CPU consumption](https://github.com/advisories/GHSA-52cp-r559-cp3m); affected `>=3.0.0 <3.15.0`
  - [JS-YAML: Quadratic CPU consumption in !!omap resolution (3.x and 4.x) — CVE-2026-59870 fix not backported](https://github.com/advisories/GHSA-5p4m-2wfm-xmqj); affected `>=3.0.0 <3.15.1`
  - [JS-YAML: Quadratic CPU consumption in !!omap resolution (3.x and 4.x) — CVE-2026-59870 fix not backported](https://github.com/advisories/GHSA-5p4m-2wfm-xmqj); affected `>=4.0.0 <4.3.1`
  - [js-yaml: maxTotalMergeKeys does not limit CPU use for empty merge sources](https://github.com/advisories/GHSA-2883-xcg3-v3hh); affected `>=3.0.0 <3.15.2`
  - [js-yaml: maxTotalMergeKeys does not limit CPU use for empty merge sources](https://github.com/advisories/GHSA-2883-xcg3-v3hh); affected `>=4.0.0 <4.3.2`
- **linkify-it** — high; direct: False; proposed fix: `True`
  - [LinkifyIt#match scan loop has quadratic algorithmic complexity](https://github.com/advisories/GHSA-22p9-wv53-3rq4); affected `<=5.0.0`
  - [linkify-it: Quadratic-complexity DoS via the `mailto:` validator scan-loop on attacker text](https://github.com/advisories/GHSA-v245-v573-v5vm); affected `<=5.0.1`
- **liquidjs** — critical; direct: False; proposed fix: `True`
  - [liquidjs has a path traversal fallback vulnerability](https://github.com/advisories/GHSA-wmfp-5q7x-987x); affected `<10.25.0`
  - [LiquidJS: memoryLimit Bypass through Negative Range Values Leads to Process Crash](https://github.com/advisories/GHSA-9r5m-9576-7f6x); affected `<=10.24.0`
  - [LiquidJS: `renderFile()` / `parseFile()` bypass configured `root` and allow arbitrary file read](https://github.com/advisories/GHSA-v273-448j-v4qj); affected `<=10.25.4`
  - [LiquidJS: ownPropertyOnly bypass via sort_natural filter — prototype property information disclosure through sorting side-channel](https://github.com/advisories/GHSA-rv5g-f82m-qrvv); affected `<=10.25.3`
  - [LiquidJS Has Memory Limit Bypass via Quadratic Amplification in `replace` Filter](https://github.com/advisories/GHSA-mmg9-6m6j-jqqx); affected `<=10.25.2`
  - [LiquidJS: Root restriction bypass for partial and layout loading through symlinked templates](https://github.com/advisories/GHSA-56p5-8mhr-2fph); affected `<=10.25.2`
  - [liquidjs has a Denial of Service via circular block reference in layout](https://github.com/advisories/GHSA-4rc3-7j7w-m548); affected `<10.25.7`
  - [LiquidJS is Vulnerable to Remote Code Execution](https://github.com/advisories/GHSA-gf2q-c269-pqgc); affected `<10.26.0`
  - [LiquidJS Vulnerable to ReDoS via Quadratic Backtracking in `strip_html` Filter Regex](https://github.com/advisories/GHSA-r7g9-xpmj-5fcq); affected `<10.26.0`
  - [LiquidJS: `pop` filter bypasses `memoryLimit` accounting that its array-filter siblings enforce](https://github.com/advisories/GHSA-g357-x5c3-c72p); affected `<=10.27.0`
  - [LiquidJS: Uncontrolled Resource Consumption in `join` filter allows template authors to bypass `memoryLimit` and crash the process](https://github.com/advisories/GHSA-4r6h-5v86-94p3); affected `<=10.27.1`
  - [LiquidJS: ownPropertyOnly bypass for inherited array indices in first/last/join/reverse/slice/compact, `.first`/`.last`, negative index, and for-loop iteration](https://github.com/advisories/GHSA-fwxr-j5w2-587m); affected `<=10.27.1`
  - [LiquidJS's `{% render %}` tag silently bypasses per-render `ownPropertyOnly:true` via `Context.spawn()`](https://github.com/advisories/GHSA-9x9p-qf8f-mvjg); affected `<10.26.0`
  - [LiquidJS has a renderLimit DoS guard bypass via empty `{% for %}` body](https://github.com/advisories/GHSA-8xx9-69p8-7jp3); affected `<10.26.0`
  - [LiquidJS's strip_html filter bypass via newline characters in HTML tags enables XSS](https://github.com/advisories/GHSA-2qv6-9wx5-cwv4); affected `<10.26.0`
  - [LiquidJS has a memory and render limit bypass via unbounded width padding in `date` filter (strftime)](https://github.com/advisories/GHSA-hh27-hf48-9f5q); affected `<=10.25.7`
  - [LiquidJS has Exponential Memory Amplification through its replace_first Filter $& Pattern](https://github.com/advisories/GHSA-6q5m-63h6-5x4v); affected `<10.25.1`
- **lodash** — high; direct: False; proposed fix: `True`
  - [lodash vulnerable to Code Injection via `_.template` imports key names](https://github.com/advisories/GHSA-r5fr-rjxr-66jc); affected `>=4.0.0 <=4.17.23`
  - [lodash vulnerable to Prototype Pollution via array path bypass in `_.unset` and `_.omit`](https://github.com/advisories/GHSA-f23m-r3pf-42rh); affected `<=4.17.23`
  - [Lodash has Prototype Pollution Vulnerability in `_.unset` and `_.omit` functions](https://github.com/advisories/GHSA-xxjr-mmjv-4gpg); affected `>=4.0.0 <=4.17.22`
- **markdown-it** — high; direct: True; proposed fix: `True`
  - [markdown-it is has a Regular Expression Denial of Service (ReDoS)](https://github.com/advisories/GHSA-38c4-r59v-3vqw); affected `>=13.0.0 <14.1.1`
  - [markdown-it: Quadratic complexity DoS in smartquotes rule via replaceAt string operations](https://github.com/advisories/GHSA-6v5v-wf23-fmfq); affected `<=14.1.1`
  - [markdown-it: Quadratic complexity in smartquotes with unmatched closing quotes](https://github.com/advisories/GHSA-r7fv-28h4-cvq7); affected `<14.3.2`
  - [markdown-it: Quadratic-time denial of service in inline HTML parsing with html enabled](https://github.com/advisories/GHSA-vfgh-jcmw-g37q); affected `<14.3.3`
  - [markdown-it: Quadratic-time rendering of a single multi-line link reference definition with default options (regression since 14.0)](https://github.com/advisories/GHSA-gfr2-rv44-r23c); affected `>=14.1.0 <14.3.3`
  - [markdown-it linkify: true has two quadratic paths, so a few hundred KB of markdown blocks the event loop for tens of seconds](https://github.com/advisories/GHSA-253c-mchw-3w2r); affected `<14.3.1`
- **minimatch** — high; direct: False; proposed fix: `True`
  - [minimatch has a ReDoS via repeated wildcards with non-matching literal in pattern](https://github.com/advisories/GHSA-3ppc-4f35-3m26); affected `<3.1.3`
  - [minimatch has a ReDoS via repeated wildcards with non-matching literal in pattern](https://github.com/advisories/GHSA-3ppc-4f35-3m26); affected `>=10.0.0 <10.2.1`
  - [minimatch has ReDoS: matchOne() combinatorial backtracking via multiple non-adjacent GLOBSTAR segments](https://github.com/advisories/GHSA-7r86-cg39-jmmj); affected `<3.1.3`
  - [minimatch has ReDoS: matchOne() combinatorial backtracking via multiple non-adjacent GLOBSTAR segments](https://github.com/advisories/GHSA-7r86-cg39-jmmj); affected `>=10.0.0 <10.2.3`
  - [minimatch ReDoS: nested *() extglobs generate catastrophically backtracking regular expressions](https://github.com/advisories/GHSA-23c5-xmqv-rm74); affected `<3.1.4`
  - [minimatch ReDoS: nested *() extglobs generate catastrophically backtracking regular expressions](https://github.com/advisories/GHSA-23c5-xmqv-rm74); affected `>=10.0.0 <10.2.3`
  - [minimatch has potential denial of service via globparts amplification](https://github.com/advisories/GHSA-g3hv-75wg-m249); affected `<11.0.1`
- **nanoid** — high; direct: False; proposed fix: `True`
  - [nanoid: non-secure generators can loop indefinitely with negative size](https://github.com/advisories/GHSA-28wg-ghj8-5hjv); affected `<3.3.16`
  - [nanoid: custom generators can loop indefinitely when size is zero](https://github.com/advisories/GHSA-2v37-7h3g-55p8); affected `<3.3.18`
  - [nanoid: Integer Overflow or Wraparound](https://github.com/advisories/GHSA-xwg4-73v4-xw9w); affected `<3.3.12`
- **picomatch** — high; direct: False; proposed fix: `True`
  - [Picomatch: Method Injection in POSIX Character Classes causes incorrect Glob Matching](https://github.com/advisories/GHSA-3v7f-55p6-f55p); affected `<2.3.2`
  - [Picomatch: Method Injection in POSIX Character Classes causes incorrect Glob Matching](https://github.com/advisories/GHSA-3v7f-55p6-f55p); affected `>=4.0.0 <4.0.4`
  - [Picomatch has a ReDoS vulnerability via extglob quantifiers](https://github.com/advisories/GHSA-c2c7-rcm5-vvqj); affected `<2.3.2`
  - [Picomatch has a ReDoS vulnerability via extglob quantifiers](https://github.com/advisories/GHSA-c2c7-rcm5-vvqj); affected `>=4.0.0 <4.0.4`
- **postcss** — high; direct: True; proposed fix: `True`
  - [PostCSS has XSS via Unescaped </style> in its CSS Stringify Output](https://github.com/advisories/GHSA-qx2v-qp2m-jg93); affected `<8.5.10`
  - [PostCSS: Arbitrary file read and information disclosure via attacker-controlled sourceMappingURL in CSS comments](https://github.com/advisories/GHSA-6g55-p6wh-862q); affected `<=8.5.11`
  - [PostCSS: incomplete fix of GHSA-6g55-p6wh-862q — attacker-controlled sourceMappingURL reads arbitrary .map files when `from` is unset](https://github.com/advisories/GHSA-fxqj-rqcc-2cmp); affected `<=8.5.22`
  - [PostCSS: Path Traversal in Previous Source Map Auto-Loading (sourceMappingURL) leads to Arbitrary .map File Disclosure](https://github.com/advisories/GHSA-r28c-9q8g-f849); affected `<=8.5.17`
- **rimraf** — moderate; direct: True; proposed fix: `{'name': 'rimraf', 'version': '4.1.4', 'isSemVerMajor': True}`
- **shell-quote** — critical; direct: False; proposed fix: `True`
  - [shell-quote quote() does not escape newlines in object .op values](https://github.com/advisories/GHSA-w7jw-789q-3m8p); affected `>=1.1.0 <=1.8.3`
  - [shell-quote: Quadratic-complexity Denial of Service in `parse()` (CWE-407)](https://github.com/advisories/GHSA-395f-4hp3-45gv); affected `<=1.8.4`
- **source-map-js** — high; direct: False; proposed fix: `True`
  - [source-map-js allows event-loop denial of service through indexed source-map section offsets](https://github.com/advisories/GHSA-68fv-2mgg-jv7q); affected `>=1.0.0 <1.2.2`
- **svgo** — high; direct: False; proposed fix: `True`
  - [SVGO DoS through entity expansion in DOCTYPE (Billion Laughs)](https://github.com/advisories/GHSA-xpqw-6gx7-v673); affected `>=2.1.0 <2.8.1`
  - [SVGO removeScripts plugin leaves some executable scripts intact](https://github.com/advisories/GHSA-2p49-hgcm-8545); affected `>=1.0.0 <2.8.3`
  - [SVGO: removeScripts incompletely sanitizes executable HTML in SVG foreignObject elements](https://github.com/advisories/GHSA-4vpr-x523-8j87); affected `>=1.0.0 <2.8.4`
  - [SVGO: removeScripts allows executable links through namespace and control-character bypasses](https://github.com/advisories/GHSA-w27v-7q3p-w38r); affected `>=1.0.0 <2.8.4`
- **ws** — high; direct: False; proposed fix: `True`
  - [ws: Uninitialized memory disclosure](https://github.com/advisories/GHSA-58qx-3vcg-4xpx); affected `>=8.0.0 <8.20.1`
  - [ws: Memory exhaustion DoS from tiny fragments and data chunks](https://github.com/advisories/GHSA-96hv-2xvq-fx4p); affected `>=8.0.0 <8.21.0`
- **yaml** — moderate; direct: False; proposed fix: `True`
  - [yaml is vulnerable to Stack Overflow via deeply nested YAML collections](https://github.com/advisories/GHSA-48c2-rrv3-qjmp); affected `>=2.0.0 <2.8.3`

### workshop.schappet.com

{'info': 0, 'low': 0, 'moderate': 3, 'high': 5, 'critical': 0, 'total': 8}

- **@11ty/recursive-copy** — moderate; direct: False; proposed fix: `True`
- **baseline-browser-mapping** — moderate; direct: False; proposed fix: `True`
  - [baseline-browser-mapping process termination on invalid input causes denial of service](https://github.com/advisories/GHSA-w5vr-8v7q-w6rv); affected `>=2.0.0 <2.11.0`
- **browserslist** — high; direct: False; proposed fix: `True`
  - [Browserslist: Unbounded memory growth (no cache eviction) via distinct query results, leading to eventual OOM](https://github.com/advisories/GHSA-c83g-rgw3-j3cx); affected `<=4.28.6`
  - [Browserslist: Uncaught crash / prototype write via untrusted browserslist-stats.json custom stats (normalizeStats)](https://github.com/advisories/GHSA-73wf-gq98-2v4g); affected `<=4.28.6`
- **markdown-it** — high; direct: False; proposed fix: `True`
  - [markdown-it: Quadratic-time denial of service in inline HTML parsing with html enabled](https://github.com/advisories/GHSA-vfgh-jcmw-g37q); affected `<14.3.3`
  - [markdown-it: Quadratic-time rendering of a single multi-line link reference definition with default options (regression since 14.0)](https://github.com/advisories/GHSA-gfr2-rv44-r23c); affected `>=14.1.0 <14.3.3`
- **minimatch** — moderate; direct: False; proposed fix: `True`
  - [minimatch has potential denial of service via globparts amplification](https://github.com/advisories/GHSA-g3hv-75wg-m249); affected `<11.0.1`
- **nanoid** — high; direct: False; proposed fix: `True`
  - [nanoid: non-secure generators can loop indefinitely with negative size](https://github.com/advisories/GHSA-28wg-ghj8-5hjv); affected `<3.3.16`
  - [nanoid: custom generators can loop indefinitely when size is zero](https://github.com/advisories/GHSA-2v37-7h3g-55p8); affected `<3.3.18`
- **postcss** — high; direct: True; proposed fix: `True`
  - [PostCSS: incomplete fix of GHSA-6g55-p6wh-862q — attacker-controlled sourceMappingURL reads arbitrary .map files when `from` is unset](https://github.com/advisories/GHSA-fxqj-rqcc-2cmp); affected `<=8.5.22`
  - [PostCSS: Path Traversal in Previous Source Map Auto-Loading (sourceMappingURL) leads to Arbitrary .map File Disclosure](https://github.com/advisories/GHSA-r28c-9q8g-f849); affected `<=8.5.17`
- **source-map-js** — high; direct: False; proposed fix: `True`
  - [source-map-js allows event-loop denial of service through indexed source-map section offsets](https://github.com/advisories/GHSA-68fv-2mgg-jv7q); affected `>=1.0.0 <1.2.2`

## Rust inventory

### actix-files 0.6.6

- [GHSA-8v2v-wjwg-vx6r](https://osv.dev/vulnerability/GHSA-8v2v-wjwg-vx6r): actix-files has a possible exposure of information vulnerability
- [GHSA-gcqf-3g44-vc9p](https://osv.dev/vulnerability/GHSA-gcqf-3g44-vc9p): [actix-files] Panic triggered by empty Range header in GET request for static file

### actix-http 3.10.0

- [GHSA-xhj4-vrgc-hr34](https://osv.dev/vulnerability/GHSA-xhj4-vrgc-hr34): actix-http has HTTP/1.1 CL.TE Request Smuggling 

### anyhow 1.0.97

- [RUSTSEC-2026-0190](https://osv.dev/vulnerability/RUSTSEC-2026-0190): Unsoundness in `Error::downcast_mut()`

### bytes 1.10.1

- [GHSA-434x-w66g-qw3r](https://osv.dev/vulnerability/GHSA-434x-w66g-qw3r): bytes has integer overflow in BytesMut::reserve
- [RUSTSEC-2026-0007](https://osv.dev/vulnerability/RUSTSEC-2026-0007): Integer overflow in `BytesMut::reserve`

### diesel 2.3.4

- [GHSA-ggxf-9f6j-w742](https://osv.dev/vulnerability/GHSA-ggxf-9f6j-w742): Diesel has possible use after free when deserializing a SQLite database via `SqliteConnection::deserialize_readonly_database`
- [GHSA-h5x4-m2qf-r4f2](https://osv.dev/vulnerability/GHSA-h5x4-m2qf-r4f2): Diesel's SQLite backend has possible UTF-8 corruption
- [GHSA-m9p2-fxp5-v3fp](https://osv.dev/vulnerability/GHSA-m9p2-fxp5-v3fp): Diesel: Command injection in Diesel's implementation of `COPY FROM`/`COPY TO`
- [GHSA-q8x8-jrhj-fh9p](https://osv.dev/vulnerability/GHSA-q8x8-jrhj-fh9p): Diesel: Possible unaligned data access for implementations of `SqliteAggregate`
- [RUSTSEC-2026-0111](https://osv.dev/vulnerability/RUSTSEC-2026-0111): Possible UTF-8 corruption in Diesels SQLite backend
- [RUSTSEC-2026-0134](https://osv.dev/vulnerability/RUSTSEC-2026-0134): Unsound access to padding bytes while serializing date/time values using the Mysql backend
- [RUSTSEC-2026-0135](https://osv.dev/vulnerability/RUSTSEC-2026-0135): Unsound transmute while debug/display printing batch Insert statements in Diesel's SQLite backend
- [RUSTSEC-2026-0136](https://osv.dev/vulnerability/RUSTSEC-2026-0136): Command injection in Diesel's implementation of `COPY FROM`/`COPY TO`
- [RUSTSEC-2026-0137](https://osv.dev/vulnerability/RUSTSEC-2026-0137): Possible unaligned data access for implementations of `SqliteAggregate`
- [RUSTSEC-2026-0172](https://osv.dev/vulnerability/RUSTSEC-2026-0172): Possible use after free when deserializing a SQLite database via `SqliteConnection::deserialize_readonly_database`

### dotenv 0.15.0

- [RUSTSEC-2021-0141](https://osv.dev/vulnerability/RUSTSEC-2021-0141): dotenv is Unmaintained

### h2 0.3.26

- [RUSTSEC-2026-0258](https://osv.dev/vulnerability/RUSTSEC-2026-0258): h2 unbounded empty DATA frames

### lettre 0.11.16

- [GHSA-4pj9-g833-qx53](https://osv.dev/vulnerability/GHSA-4pj9-g833-qx53): lettre has TLS hostname verification disabled when using Boring TLS backend
- [RUSTSEC-2026-0141](https://osv.dev/vulnerability/RUSTSEC-2026-0141): TLS hostname verification disabled when using Boring TLS backend

### openssl 0.10.72

- [GHSA-8c75-8mhr-p7r9](https://osv.dev/vulnerability/GHSA-8c75-8mhr-p7r9): rust-openssl has incorrect bounds assertion in aes key wrap
- [GHSA-ghm9-cr32-g9qj](https://osv.dev/vulnerability/GHSA-ghm9-cr32-g9qj): rust-openssl: rustMdCtxRef::digest_final() writes past caller buffer with no length check
- [GHSA-hppc-g8h3-xhp3](https://osv.dev/vulnerability/GHSA-hppc-g8h3-xhp3): rust-openssl: Unchecked callback length in PSK/cookie trampolines leaks adjacent memory to peer
- [GHSA-phqj-4mhp-q6mq](https://osv.dev/vulnerability/GHSA-phqj-4mhp-q6mq): rust-openssl: Potential out-of-bounds write in `CipherCtxRef::cipher_update_inplace` for AES-KW-PAD ciphers
- [GHSA-pqf5-4pqq-29f5](https://osv.dev/vulnerability/GHSA-pqf5-4pqq-29f5): rust-openssl: Deriver::derive and PkeyCtxRef::derive can overflow short buffers on OpenSSL 1.1.1
- [GHSA-xmgf-hq76-4vx2](https://osv.dev/vulnerability/GHSA-xmgf-hq76-4vx2): rust-opennssl has an Out-of-bounds read in PEM password callback when returning an oversized length
- [GHSA-xp3w-r5p5-63rr](https://osv.dev/vulnerability/GHSA-xp3w-r5p5-63rr): rust-openssl has undefined behavior in X509Ref::ocsp_responders for certificates with non-UTF-8 OCSP URLs
- [GHSA-xv59-967r-8726](https://osv.dev/vulnerability/GHSA-xv59-967r-8726): rust-openssl vulnerable to heap buffer overflow when encrypting with AES key-wrap-with-padding

### rand 0.8.5

- [GHSA-cq8v-f236-94qc](https://osv.dev/vulnerability/GHSA-cq8v-f236-94qc): Rand is unsound with a custom logger using rand::rng()
- [RUSTSEC-2026-0097](https://osv.dev/vulnerability/RUSTSEC-2026-0097): Rand is unsound with a custom logger using `rand::rng()`

### rand 0.9.1

- [GHSA-cq8v-f236-94qc](https://osv.dev/vulnerability/GHSA-cq8v-f236-94qc): Rand is unsound with a custom logger using rand::rng()
- [RUSTSEC-2026-0097](https://osv.dev/vulnerability/RUSTSEC-2026-0097): Rand is unsound with a custom logger using `rand::rng()`

### rand 0.10.0

- [GHSA-cq8v-f236-94qc](https://osv.dev/vulnerability/GHSA-cq8v-f236-94qc): Rand is unsound with a custom logger using rand::rng()
- [RUSTSEC-2026-0097](https://osv.dev/vulnerability/RUSTSEC-2026-0097): Rand is unsound with a custom logger using `rand::rng()`

### rustls-pemfile 1.0.4

- [RUSTSEC-2025-0134](https://osv.dev/vulnerability/RUSTSEC-2025-0134): rustls-pemfile is unmaintained

### time 0.3.41

- [GHSA-r6v5-fh4h-64xc](https://osv.dev/vulnerability/GHSA-r6v5-fh4h-64xc): time vulnerable to stack exhaustion Denial of Service attack
- [RUSTSEC-2026-0009](https://osv.dev/vulnerability/RUSTSEC-2026-0009): Denial of Service via Stack Exhaustion

### tokio 1.48.0

- [RUSTSEC-2026-0386](https://osv.dev/vulnerability/RUSTSEC-2026-0386): `AsyncFd::new` and related constructors violate I/O safety

### unsafe-libyaml 0.2.11

- [RUSTSEC-2024-0449](https://osv.dev/vulnerability/RUSTSEC-2024-0449): unsafe-libyaml is unmaintained

### zstd 0.13.3

- [RUSTSEC-2026-0391](https://osv.dev/vulnerability/RUSTSEC-2026-0391): Data from an abandoned stream leaks into the next stream on a reused context

### zstd-safe 7.2.4

- [RUSTSEC-2026-0395](https://osv.dev/vulnerability/RUSTSEC-2026-0395): Use-after-free with `CParameter::StableInBuffer`
- [RUSTSEC-2026-0396](https://osv.dev/vulnerability/RUSTSEC-2026-0396): `Seekable` reads a NULL or out-of-bounds seek table
- [RUSTSEC-2026-0397](https://osv.dev/vulnerability/RUSTSEC-2026-0397): `OutBuffer::around_pos` exposes uninitialized memory
- [RUSTSEC-2026-0398](https://osv.dev/vulnerability/RUSTSEC-2026-0398): `Seekable::decompress` sets a `Vec` length beyond its capacity for offsets past the end
- [RUSTSEC-2026-0399](https://osv.dev/vulnerability/RUSTSEC-2026-0399): Use-after-free through `init_using_cdict` and `init_using_ddict`
- [RUSTSEC-2026-0400](https://osv.dev/vulnerability/RUSTSEC-2026-0400): Use-after-free of a dictionary after a one-shot call on a context with an open stream
- [RUSTSEC-2026-0401](https://osv.dev/vulnerability/RUSTSEC-2026-0401): Out-of-bounds read in `train_from_buffer` when sample sizes overflow
- [RUSTSEC-2026-0402](https://osv.dev/vulnerability/RUSTSEC-2026-0402): Heap buffer overflow in `CCtx::try_clone` on a multithreaded context
- [RUSTSEC-2026-0403](https://osv.dev/vulnerability/RUSTSEC-2026-0403): Uninitialized memory exposed when streaming decompression of a legacy frame fails
- [RUSTSEC-2026-0404](https://osv.dev/vulnerability/RUSTSEC-2026-0404): Double free in `DCtx::try_clone`
- [RUSTSEC-2026-0405](https://osv.dev/vulnerability/RUSTSEC-2026-0405): Out-of-bounds read with an out-of-range `InBuffer::pos`
- [RUSTSEC-2026-0406](https://osv.dev/vulnerability/RUSTSEC-2026-0406): Use-after-free when changing a multithreaded context with an unfinished frame

### zstd-sys 2.0.15+zstd.1.5.7

- [RUSTSEC-2026-0410](https://osv.dev/vulnerability/RUSTSEC-2026-0410): WebAssembly allocator shim corrupts memory on allocation failure
