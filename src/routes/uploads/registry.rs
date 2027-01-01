use super::{upload_image_url, upload_request_origin};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::draft_revisions,
    types::MemberRole,
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpRequest, HttpResponse, web};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Integer, Nullable, Text},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use uuid::Uuid;

pub(super) struct NewUpload<'a> {
    pub id: Uuid,
    pub host: i32,
    pub owner: i32,
    pub filename: &'a str,
    pub path: &'a str,
    pub mime: &'a str,
    pub size: i64,
}

pub(super) fn record(conn: &mut SqliteConnection, upload: NewUpload<'_>) -> QueryResult<()> {
    diesel::sql_query("INSERT INTO uploads (id,host_id,uploaded_by,original_filename,file_path,content_type,size_bytes)
        VALUES (?,?,?,?,?,?,?)")
        .bind::<Text,_>(upload.id.to_string()).bind::<Integer,_>(upload.host)
        .bind::<Integer,_>(upload.owner).bind::<Text,_>(upload.filename)
        .bind::<Text,_>(upload.path).bind::<Text,_>(upload.mime).bind::<BigInt,_>(upload.size)
        .execute(conn)?;
    Ok(())
}

#[derive(Serialize, QueryableByName)]
struct Upload {
    #[diesel(sql_type=BigInt)]
    cursor: i64,
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    original_filename: String,
    #[diesel(sql_type=Text)]
    file_path: String,
    #[diesel(sql_type=Text)]
    uploaded_at: String,
    #[diesel(sql_type=Nullable<Integer>)]
    uploaded_by: Option<i32>,
    #[diesel(sql_type=Nullable<Text>)]
    username: Option<String>,
    #[diesel(sql_type=Text)]
    content_type: String,
    #[diesel(sql_type=BigInt)]
    size_bytes: i64,
    #[diesel(sql_type=Nullable<Text>)]
    document_id: Option<String>,
    #[diesel(sql_type=Nullable<Text>)]
    sheet_id: Option<String>,
    #[diesel(sql_type=Text)]
    review_status: String,
    #[diesel(sql_type=Nullable<Text>)]
    removed_at: Option<String>,
    #[diesel(sql_type=Nullable<Integer>)]
    removed_by: Option<i32>,
}

#[derive(Default, Deserialize)]
pub(super) struct Filter {
    before: Option<i64>,
    q: Option<String>,
    status: Option<String>,
}

fn search(
    conn: &mut SqliteConnection,
    host: i32,
    filter: &Filter,
) -> Result<Vec<Upload>, AppError> {
    let q = filter.q.as_deref().unwrap_or("").trim();
    let status = filter.status.as_deref().unwrap_or("active");
    if !matches!(status, "active" | "pending" | "reviewed" | "removed") || q.len() > 256 {
        return Err(AppError::BadRequest("Invalid upload filter".into()));
    }
    Ok(diesel::sql_query(
        "SELECT u.rowid AS cursor,u.*,users.username FROM uploads u
        LEFT JOIN users ON users.id=u.uploaded_by
        WHERE u.host_id=?1 AND u.rowid < ?2
        AND ((?3='active' AND u.removed_at IS NULL) OR u.review_status=?3)
        AND (?4='' OR instr(lower(u.original_filename),lower(?4))>0
         OR instr(lower(users.username),lower(?4))>0 OR instr(upper(u.sheet_id),upper(?4))>0
         OR instr(u.document_id,?4)>0 OR instr(u.id,?4)>0)
        ORDER BY u.rowid DESC LIMIT 31",
    )
    .bind::<Integer, _>(host)
    .bind::<BigInt, _>(filter.before.unwrap_or(i64::MAX))
    .bind::<Text, _>(status)
    .bind::<Text, _>(q)
    .load(conn)?)
}

pub(super) async fn list(
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
    filter: web::Query<Filter>,
    req: HttpRequest,
) -> Result<HttpResponse, actix_web::Error> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    let mut rows = search(&mut *data.db_conn()?, host.0.id, &filter)?;
    let before = if rows.len() > 30 {
        rows.truncate(30);
        rows.last().map(|r| r.cursor)
    } else {
        None
    };
    let origin = upload_request_origin(&req)?;
    let mut uploads = Vec::new();
    for row in rows {
        let mut value = json!(row);
        if row.removed_at.is_none() {
            if let Some(full) = super::photos::full_name(&row.file_path) {
                if Path::new(&data.settings.web_config.upload_dir)
                    .join(&full)
                    .is_file()
                {
                    value["full_url"] = json!(upload_image_url(
                        origin.clone(),
                        &data.settings.web_config.image_site_path,
                        &full
                    )?);
                }
            }
            value["url"] = json!(upload_image_url(
                origin.clone(),
                &data.settings.web_config.image_site_path,
                &row.file_path
            )?);
        }
        uploads.push(value);
    }
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"uploads":uploads,"before":before})))
}

pub(super) async fn review(
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    let changed = diesel::sql_query(
        "UPDATE uploads SET review_status='reviewed', reviewed_by=?, reviewed_at=CURRENT_TIMESTAMP
        WHERE host_id=? AND id=? AND review_status='pending'",
    )
    .bind::<Integer, _>(auth.user_id)
    .bind::<Integer, _>(host.0.id)
    .bind::<Text, _>(id.to_string())
    .execute(&mut *data.db_conn()?)?;
    if changed == 0 {
        return Err(AppError::NotFound("Pending upload".into()));
    }
    Ok(HttpResponse::NoContent().finish())
}

#[derive(QueryableByName)]
struct Removal {
    #[diesel(sql_type=Text)]
    file_path: String,
    #[diesel(sql_type=Nullable<Integer>)]
    paper_draft: Option<i32>,
}

fn remove_file(
    conn: &mut SqliteConnection,
    root: &Path,
    host: i32,
    actor: i32,
    id: Uuid,
) -> Result<(), AppError> {
    // Retain temporary hard links until the audit change commits. If either
    // removal or the transaction fails, restore any missing public files.
    let mut backups = Vec::new();
    let result = conn.immediate_transaction(|conn| {
        let row=diesel::sql_query("SELECT u.file_path,CASE WHEN u.sheet_id IS NOT NULL AND d.host_id=u.host_id
            AND d.doc_type='enter_workspace' AND d.status='draft' AND d.submitted_by=u.uploaded_by
            THEN d.id END AS paper_draft FROM uploads u
            LEFT JOIN draft_documents dd ON dd.document_id=u.document_id
            LEFT JOIN drafts d ON d.id=dd.current_draft_id
            WHERE u.id=? AND u.host_id=? AND u.removed_at IS NULL")
            .bind::<Text,_>(id.to_string()).bind::<Integer,_>(host).get_result::<Removal>(conn)?;
        let path=Path::new(&row.file_path);
        if root.as_os_str().is_empty() || path.components().count()!=1 ||
           path.file_stem().and_then(|v|v.to_str())!=Some(id.to_string().as_str()) {
            return Err(AppError::Internal("Invalid stored upload path".into()));
        }
        // Change only the current paper record. Preserve revision history.
        if let Some(draft_id)=row.paper_draft {
            draft_revisions::change(conn,draft_id,Some(actor),"remove_upload",|draft|{
                let Some(mut tree)=draft.details.as_deref().and_then(|s|serde_json::from_str::<serde_json::Value>(s).ok()) else {return};
                if let Some(photos)=tree.pointer_mut("/entries/0/photos").and_then(serde_json::Value::as_array_mut){
                    let count=photos.len();
                    photos.retain(|p|!p["url"].as_str().is_some_and(|url|url.rsplit('/').next()==Some(&row.file_path)));
                    if count!=photos.len(){draft.details=Some(tree.to_string());}
                }
            })?;
        }
        diesel::sql_query("UPDATE uploads SET review_status='removed',removed_at=CURRENT_TIMESTAMP,removed_by=? WHERE id=? AND host_id=?")
            .bind::<Integer,_>(actor).bind::<Text,_>(id.to_string()).bind::<Integer,_>(host).execute(conn)?;
        let files = super::photos::full_name(&row.file_path).into_iter().chain([row.file_path]);
        for name in files {
            let file = root.join(name);
            let backup = tempfile::Builder::new().prefix(".removing-").tempfile_in(root)
                .map_err(|_| AppError::Internal("Cannot stage upload removal".into()))?;
            let backup = backup.into_temp_path();
            std::fs::remove_file(&backup).map_err(|_| AppError::Internal("Cannot stage upload removal".into()))?;
            match std::fs::hard_link(&file, &backup) {
                Ok(()) => backups.push((file, backup)),
                Err(e) if e.kind()==std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(AppError::Internal("Cannot stage upload removal".into())),
            }
        }
        for (file, _) in &backups {
            std::fs::remove_file(file).map_err(|_| AppError::Internal("Unable to remove upload".into()))?;
        }
        Ok(())
    });
    if result.is_err() {
        for (file, backup) in backups {
            if let Err(e) = std::fs::hard_link(&backup, &file) {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    log::error!(
                        "Unable to restore upload {id}: {e}. Recovery file: {:?}",
                        backup.keep()
                    );
                }
            }
        }
    }
    result
}

pub(super) async fn remove(
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
    id: web::Path<Uuid>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    remove_file(
        &mut *data.db_conn()?,
        Path::new(&data.settings.web_config.upload_dir),
        host.0.id,
        auth.user_id,
        *id,
    )?;
    Ok(HttpResponse::NoContent().finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{middleware::host::HostInfo, models::drafts::get_draft};
    use actix_session::SessionExt;
    use actix_web::{App, HttpMessage, dev::Service, http::StatusCode};
    use diesel::connection::SimpleConnection;
    use std::{fs, rc::Rc};

    fn install(conn: &mut SqliteConnection) {
        conn.batch_execute("PRAGMA foreign_keys=ON;
         CREATE TABLE users(id INTEGER PRIMARY KEY, username TEXT,email TEXT DEFAULT 'test@example.org',
          password_hash TEXT DEFAULT '',created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,profile_picture TEXT,
          user_details TEXT DEFAULT '{}', is_active BOOLEAN DEFAULT 1);
         CREATE TABLE roles(id INTEGER PRIMARY KEY,name TEXT);
         CREATE TABLE memberships(id INTEGER PRIMARY KEY,user_id INTEGER,role_id INTEGER,host_id INTEGER,active BOOLEAN);
         INSERT INTO roles VALUES(1,'member'),(2,'admin');
         INSERT INTO memberships VALUES(1,7,1,1,1),(2,8,2,1,1),(3,9,2,2,1);").unwrap();
        conn.batch_execute(include_str!(
            "../../../migrations/2026-01-04-170231_drafts/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../../migrations/2026-11-05-000001_draft_revisions/up.sql"
        ))
        .unwrap();
        crate::test_support::db::install_draft_graph(conn);
        conn.batch_execute("UPDATE users SET username='member-' || id;")
            .unwrap();
        conn.batch_execute(include_str!(
            "../../../migrations/2026-12-25-000001_uploads/up.sql"
        ))
        .unwrap();
    }

    #[actix_web::test]
    async fn upload_link_review_and_site_scoped_removal() {
        use actix_web::test;
        use diesel::r2d2::{ConnectionManager, Pool};
        let root = tempfile::tempdir().unwrap();
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::<SqliteConnection>::new(":memory:"))
            .unwrap();
        install(&mut pool.get().unwrap());
        let mut settings = crate::settings::Settings::default();
        settings.web_config.upload_dir = root.path().to_str().unwrap().into();
        settings.web_config.image_site_path = "/images".into();
        let data = web::Data::new(AppState {
            db_pool: pool.clone(),
            settings,
            hb: Default::default(),
            rate_limiter: Default::default(),
        });
        let app = test::init_service(
            App::new()
                .app_data(data)
                .wrap_fn(|req, srv| {
                    if let Some(user) = req.headers().get("test-user") {
                        req.get_session()
                            .insert("user_id", user.to_str().unwrap().parse::<i32>().unwrap())
                            .unwrap();
                    }
                    req.extensions_mut().insert(HostContext(Rc::new(HostInfo {
                        id: 1,
                        slug: "site".into(),
                        host_name: "site.test".into(),
                        display_name: "Site".into(),
                        base_url: "https://site.test".into(),
                    })));
                    srv.call(req)
                })
                .service(web::scope("/api/upload").service(super::super::scope(
                    &crate::routes::RoutePath::new(&["/api", "upload"]),
                ))),
        )
        .await;
        let req = |req: test::TestRequest, user: &str| {
            req.insert_header(("Host", "site.test"))
                .insert_header(("test-user", user.to_owned()))
                .to_request()
        };
        let mut original = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(1536, 768)
            .write_to(&mut original, image::ImageFormat::Jpeg)
            .unwrap();
        let bytes = original.into_inner();
        let mut multipart = b"--test\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skagit.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n".to_vec();
        multipart.extend_from_slice(&bytes);
        multipart.extend_from_slice(b"\r\n--test--\r\n");
        let response = test::call_service(
            &app,
            req(
                test::TestRequest::post()
                    .uri("/api/upload")
                    .insert_header(("Content-Type", "multipart/form-data; boundary=test"))
                    .set_payload(multipart),
                "7",
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let result: serde_json::Value = test::read_body_json(response).await;
        let url = result["url"].as_str().unwrap();
        let filename = url.rsplit('/').next().unwrap();
        assert_eq!(
            image::image_dimensions(root.path().join(filename)).unwrap(),
            (1024, 512)
        );
        let full = format!("{}_full.jpg", result["id"].as_str().unwrap());
        assert!(result["full_url"].as_str().unwrap().ends_with(&full));
        assert_eq!(fs::read(root.path().join(&full)).unwrap(), bytes);
        let list = "/api/upload/admin";
        let remove = format!("{list}/{}", result["id"].as_str().unwrap());
        for user in ["7", "9"] {
            for action in [
                test::TestRequest::get().uri(list),
                test::TestRequest::delete().uri(&remove),
                test::TestRequest::post().uri(&format!("{remove}/review")),
            ] {
                assert_eq!(
                    test::call_service(&app, req(action, user)).await.status(),
                    StatusCode::FORBIDDEN
                );
            }
        }
        let details=json!({"version":1,"entries":[{"id":1,"metadata":{"sheetId":"SE2FY-AP3QM"},"photos":[{"url":url},{"url":"other.jpg"}]}]}).to_string();
        {
            let mut c = pool.get().unwrap();
            diesel::sql_query("INSERT INTO drafts(id,host_id,submitted_by,doc_type,title,details,body_md) VALUES (1,1,7,'enter_workspace','Test',?,'')")
            .bind::<Text,_>(details).execute(&mut c).unwrap();
            let draft = crate::schema::drafts::table.find(1).first(&mut c).unwrap();
            draft_revisions::register(&mut c, &draft).unwrap();
        }
        let rows: serde_json::Value = test::call_and_read_body_json(
            &app,
            req(
                test::TestRequest::get().uri("/api/upload/admin?q=se2fy"),
                "8",
            ),
        )
        .await;
        let row = &rows["uploads"][0];
        assert_eq!(row["username"], "member-7");
        assert_eq!(row["original_filename"], "skagit.jpg");
        assert_eq!(row["size_bytes"], bytes.len());
        assert_eq!(row["full_url"], result["full_url"]);
        assert_eq!(row["url"], url);
        assert_eq!(row["sheet_id"], "SE2FY-AP3QM");
        assert!(row["document_id"].is_string());
        assert_eq!(
            test::call_service(
                &app,
                req(
                    test::TestRequest::post().uri(&format!("{remove}/review")),
                    "8"
                )
            )
            .await
            .status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(
            test::call_service(&app, req(test::TestRequest::delete().uri(&remove), "8"))
                .await
                .status(),
            StatusCode::NO_CONTENT
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        assert_eq!(
            test::call_service(&app, req(test::TestRequest::delete().uri(&remove), "8"))
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
        let mut c = pool.get().unwrap();
        let updated = get_draft(&mut c, 1).unwrap();
        assert_ne!(updated.id, 1);
        let text = updated.details.unwrap();
        assert!(!text.contains(filename) && text.contains("other.jpg"));
        assert!(search(&mut c, 1, &Filter::default()).unwrap().is_empty());
        let removed = search(
            &mut c,
            1,
            &Filter {
                status: Some("removed".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(removed[0].removed_by, Some(8));
    }

    #[test]
    fn removal_rejects_other_hosts_and_rolls_back_file_errors() {
        let mut c = SqliteConnection::establish(":memory:").unwrap();
        install(&mut c);
        let root = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let path = format!("{id}.jpg");
        record(
            &mut c,
            NewUpload {
                id,
                host: 1,
                owner: 7,
                filename: "test.jpg",
                path: &path,
                mime: "image/jpeg",
                size: 1,
            },
        )
        .unwrap();
        fs::create_dir(root.path().join(&path)).unwrap();
        let full = root.path().join(format!("{id}_full.jpg"));
        fs::write(&full, b"original").unwrap();
        assert!(matches!(
            remove_file(&mut c, root.path(), 2, 9, id),
            Err(AppError::NotFound(_))
        ));
        assert!(remove_file(&mut c, root.path(), 1, 8, id).is_err());
        assert_eq!(fs::read(full).unwrap(), b"original");
        assert_eq!(search(&mut c, 1, &Filter::default()).unwrap().len(), 1);
        assert!(search(&mut c, 2, &Filter::default()).unwrap().is_empty());
        c.batch_execute(include_str!(
            "../../../migrations/2026-12-25-000001_uploads/down.sql"
        ))
        .unwrap();
    }
}
