//! Registration binds an immutable instruction snapshot to the account, across browsers.
use super::{RoutePath, register};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::{draft_revisions, drafts, flow_events::NewFlowEvent},
    services::{draft_service::DraftService, ledger_service::LedgerService},
    types::{DocType, JsonField, MemberRole, method::Method},
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpResponse, web};
use diesel::{
    prelude::*,
    sql_types::{Integer, Nullable, Text},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub const SITE: &str = "my.regenerateskagit.org";
fn member_site(host: &HostContext) -> Result<(), AppError> {
    if host.0.host_name != SITE {
        return Err(AppError::NotFound("Member site only".into()));
    }
    Ok(())
}
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Source {
    document: String,
    revision: String,
    work_set: String,
    title: String,
    instructions: Vec<String>,
    invitation_id: Option<String>,
    tag: Option<String>,
}
fn defaults() -> Vec<Source> {
    // Bump the revision when changing instructions. Registration rejects stale choices.
    let templates = [
        (
            "landscape",
            "Record a Story of Your Landscape",
            "Choose a place you know. Describe a change you have noticed, who it affects and what you hope happens next. Add a photo or sketch if you like, then write your story.",
        ),
        (
            "tree",
            "Sit with a Tree",
            "Find a tree you can visit safely. Sit quietly for ten minutes. Notice the light, sounds and living things around it. Record what surprised you and tell the story of your visit.",
        ),
        (
            "event",
            "Report on an Event",
            "Record where and when you gathered, why people came and what happened. Ask permission before including names or photos. Describe one outcome and a next step.",
        ),
    ];
    templates
        .into_iter()
        .map(|(id, title, body)| Source {
            document: format!("onboarding-{id}"),
            revision: format!("{id}-v1"),
            work_set: id.into(),
            title: title.into(),
            instructions: vec![body.into()],
            invitation_id: None,
            tag: Some("onboarding-default".into()),
        })
        .collect()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    default_id: Option<String>,
    invitation_id: Option<String>,
    passcode: Option<String>,
}
#[derive(QueryableByName)]
struct Invitation {
    #[diesel(sql_type=Text)]
    source: String,
    #[diesel(sql_type=Text)]
    passcode_hash: String,
}
fn invalid() -> AppError {
    AppError::BadRequest("Choose a valid Work Set or check your invitation ID and passcode.".into())
}
fn decode(raw: &str) -> Result<Source, AppError> {
    serde_json::from_str(raw)
        .map_err(|_| AppError::Internal("Could not read pinned instructions".into()))
}
pub fn resolve(
    conn: &mut SqliteConnection,
    host: i32,
    choice: &Choice,
) -> Result<Source, AppError> {
    match (&choice.default_id, &choice.invitation_id, &choice.passcode) {
        (Some(id), None, None) => defaults()
            .into_iter()
            .find(|s| s.revision == *id)
            .ok_or_else(invalid),
        (None, Some(id), Some(code))
            if !code.trim().is_empty() && code.len() <= 72 && Uuid::parse_str(id).is_ok() =>
        {
            let row = diesel::sql_query(
                "SELECT source,passcode_hash FROM onboarding_invitations WHERE host_id=? AND id=?",
            )
            .bind::<Integer, _>(host)
            .bind::<Text, _>(id)
            .get_result::<Invitation>(conn)
            .optional()?
            .ok_or_else(invalid)?;
            if !bcrypt::verify(code, &row.passcode_hash)? {
                return Err(invalid());
            }
            let source = decode(&row.source)?;
            if source.invitation_id.as_ref() != Some(id) {
                return Err(invalid());
            }
            Ok(source)
        }
        _ => Err(invalid()),
    }
}
pub fn reserve(
    conn: &mut SqliteConnection,
    host: i32,
    user: i32,
    source: &Source,
) -> Result<(), AppError> {
    diesel::sql_query(
        "INSERT INTO work_set_onboarding(host_id,user_id,invitation_id,source) VALUES (?,?,?,?)",
    )
    .bind::<Integer, _>(host)
    .bind::<Integer, _>(user)
    .bind::<Nullable<Text>, _>(&source.invitation_id)
    .bind::<Text, _>(json!(source).to_string())
    .execute(conn)?;
    Ok(())
}
#[derive(QueryableByName)]
struct Binding {
    #[diesel(sql_type=Text)]
    source: String,
    #[diesel(sql_type=Nullable<Text>)]
    recipient_document: Option<String>,
}
fn binding(conn: &mut SqliteConnection, host: i32, user: i32) -> Result<Option<Binding>, AppError> {
    Ok(diesel::sql_query(
        "SELECT source,recipient_document FROM work_set_onboarding WHERE host_id=? AND user_id=?",
    )
    .bind::<Integer, _>(host)
    .bind::<Integer, _>(user)
    .get_result(conn)
    .optional()?)
}
// Called only after successful authentication of an active user. Serialize first logins.
pub fn finish(conn: &mut SqliteConnection, host: i32, user: i32) -> Result<bool, AppError> {
    if !matches!(
        binding(conn, host, user)?,
        Some(Binding {
            recipient_document: None,
            ..
        })
    ) {
        return Ok(false);
    }
    conn.immediate_transaction(|conn| {
        let Some(Binding {
            source,
            recipient_document: None,
        }) = binding(conn, host, user)?
        else {
            return Ok(false);
        };
        let source = decode(&source)?;
        let document = Uuid::new_v4();
        let commit = Uuid::new_v4().to_string();
        let payload = recipient_draft(&source, host, user, &commit)?;
        DraftService::create_draft_with_id(conn, &payload, Some(document))?;
        let actor = LedgerService::get_user_entity_id(conn, host, user)?;
        let now = chrono::Utc::now().naive_utc();
        let event = NewFlowEvent {
            id: Uuid::new_v4().to_string(),
            timestamp: now,
            recorded_at: now,
            from_entity: actor.clone(),
            to_entity: document.to_string(),
            created_by: actor,
            host_id: host,
            resource_type: "work_set_started".into(),
            quantity_value: 1.,
            quantity_unit: "count".into(),
            notes: Some(format!(
                "User {user} started from Work Set {}",
                source.title
            )),
            details: JsonField(json!({
                "user_id": user,
                "source_document": source.document,
                "source_work_set": source.work_set,
                "source_revision": source.revision,
                "invitation_id": source.invitation_id,
                "entry_path": if source.invitation_id.is_some() {"invitation"} else {"join"},
                "recipient_work_set": commit
            })),
        };
        diesel::insert_into(crate::schema::flow_events::table)
            .values(event)
            .execute(conn)?;
        diesel::sql_query(
            "UPDATE work_set_onboarding SET recipient_document=? WHERE host_id=? AND user_id=?",
        )
        .bind::<Text, _>(document.to_string())
        .bind::<Integer, _>(host)
        .bind::<Integer, _>(user)
        .execute(conn)?;
        Ok(true)
    })
}

fn recipient_draft(
    source: &Source,
    host: i32,
    user: i32,
    commit: &str,
) -> Result<drafts::NewDraft, AppError> {
    let now = chrono::Utc::now();
    let tree = json!({
        "version":1, "trashedIds":[], "workSetStatuses":true,
        "entries":[{
            "id":1, "parentId":null, "interest":source.title, "notes":"",
            "location":"", "tags":[], "status":"In Progress"
        }],
        "commits":[{
            "id":commit, "startingEnterId":1, "name":source.title, "savedAt":now.to_rfc3339(),
            "timing":{"startDate":"","endDate":"","estimatedMinutes":null},
            "results":[{
                "entryId":1, "status":"", "notes":"", "actualMinutes":null,
                "completedOn":"", "beforePhoto":"", "afterPhoto":""
            }]
        }]
    });
    serde_json::from_value(json!({
        "doc_type":"enter_workspace", "title":source.title, "body_md":"",
        "meta":{"onboarding":true}, "details":tree.to_string(), "submitted_by":user,
        "host_id":host, "status":"draft", "submitted_at":now.naive_utc()
    }))
    .map_err(|_| AppError::Internal("Could not create Work Set".into()))
}

async fn choices(host: HostContext) -> Result<HttpResponse, AppError> {
    member_site(&host)?;
    Ok(HttpResponse::Ok().json(defaults()))
}
async fn preview(
    host: HostContext,
    data: web::Data<AppState>,
    choice: web::Json<Choice>,
) -> Result<HttpResponse, AppError> {
    member_site(&host)?;
    let mut conn = data.db_conn()?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(resolve(&mut conn, host.0.id, &choice)?))
}
async fn mine(
    host: HostContext,
    data: web::Data<AppState>,
    auth: AuthContext,
) -> Result<HttpResponse, AppError> {
    member_site(&host)?;
    require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let mut conn = data.db_conn()?;
    let value = match binding(&mut conn, host.0.id, auth.user_id)? {
        Some(Binding {
            source,
            recipient_document: Some(document),
        }) => json!({"source":decode(&source)?,"document":document}),
        _ => Value::Null,
    };
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(value))
}

#[derive(Deserialize)]
struct Share {
    document: String,
    revision: String,
    work_set: String,
}
fn snapshot(
    conn: &mut SqliteConnection,
    host: i32,
    user: i32,
    input: &Share,
) -> Result<Source, AppError> {
    let head = draft_revisions::document_head(conn, &input.document)?;
    let draft = drafts::get_draft(conn, head)?;
    if draft.host_id != host
        || draft.submitted_by != user
        || draft.doc_type != DocType::EnterWorkspace
        || draft.status == "deleted"
    {
        return Err(invalid());
    }
    let revision = draft_revisions::metadata(conn, draft.id)?;
    if revision.revision_id != input.revision {
        return Err(AppError::Conflict(
            "Reload the latest Work Set before sharing.".into(),
        ));
    }
    let tree: Value = serde_json::from_str(draft.details.as_deref().unwrap_or_default())
        .map_err(|_| invalid())?;
    let commit = tree["commits"]
        .as_array()
        .and_then(|items| items.iter().find(|c| c["id"] == input.work_set))
        .ok_or_else(invalid)?;
    let entries = tree["entries"].as_array().ok_or_else(invalid)?;
    let mut instructions = vec![];
    for result in commit["results"].as_array().ok_or_else(invalid)? {
        let id = result["entryId"].as_u64().ok_or_else(invalid)?;
        if tree["trashedIds"]
            .as_array()
            .is_some_and(|ids| ids.contains(&json!(id)))
        {
            return Err(invalid());
        }
        let item = entries.iter().find(|e| e["id"] == id).ok_or_else(invalid)?;
        let text = ["interest", "notes", "md_body", "body_md"]
            .iter()
            .filter_map(|k| item[*k].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if text.is_empty() {
            return Err(invalid());
        }
        instructions.push(text);
    }
    if instructions.is_empty() {
        return Err(invalid());
    }
    let title = commit["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            entries
                .iter()
                .find(|e| e["id"] == commit["startingEnterId"])?
                .get("interest")?
                .as_str()
        })
        .ok_or_else(invalid)?;
    Ok(Source {
        document: input.document.clone(),
        revision: revision.revision_id,
        work_set: input.work_set.clone(),
        title: title.into(),
        instructions,
        invitation_id: Some(Uuid::new_v4().to_string()),
        tag: None,
    })
}
async fn share(
    host: HostContext,
    data: web::Data<AppState>,
    auth: AuthContext,
    input: web::Json<Share>,
) -> Result<HttpResponse, AppError> {
    member_site(&host)?;
    require_role_for_host(&auth, host.0.id, &[MemberRole::Admin])?;
    let mut conn = data.db_conn()?;
    let source = snapshot(&mut conn, host.0.id, auth.user_id, &input)?;
    let code = Uuid::new_v4().simple().to_string()[..16].to_owned();
    let hash = bcrypt::hash(&code, bcrypt::DEFAULT_COST)?;
    diesel::sql_query(
        "INSERT INTO onboarding_invitations(id,host_id,passcode_hash,source) VALUES (?,?,?,?)",
    )
    .bind::<Text, _>(source.invitation_id.as_deref().ok_or_else(invalid)?)
    .bind::<Integer, _>(host.0.id)
    .bind::<Text, _>(hash)
    .bind::<Text, _>(json!(source).to_string())
    .execute(&mut conn)?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"invitation_id":source.invitation_id,"passcode":code})))
}
pub fn configure(cfg: &mut web::ServiceConfig, path: &RoutePath) {
    let p = path.as_str();
    cfg.service(register(
        "onboarding_defaults",
        Method::GET,
        p,
        "onboarding/defaults",
        choices,
        MemberRole::Public,
    ))
    .service(register(
        "onboarding_preview",
        Method::POST,
        p,
        "onboarding/preview",
        preview,
        MemberRole::Public,
    ))
    .service(register(
        "onboarding_mine",
        Method::GET,
        p,
        "onboarding/mine",
        mine,
        MemberRole::Member,
    ))
    .service(register(
        "onboarding_share",
        Method::POST,
        p,
        "onboarding/share",
        share,
        MemberRole::Admin,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;
    fn database() -> SqliteConnection {
        let mut c = SqliteConnection::establish(":memory:").unwrap();
        install(&mut c);
        c
    }
    fn install(c: &mut SqliteConnection) {
        c.batch_execute("PRAGMA foreign_keys=ON;").unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-01-04-170231_drafts/up.sql"
        ))
        .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"
        ))
        .unwrap();
        c.batch_execute(include_str!(
            "../../migrations/2026-11-05-000001_draft_revisions/up.sql"
        ))
        .unwrap();
        crate::test_support::db::install_draft_graph(c);
        c.batch_execute(include_str!(
            "../../migrations/2026-12-20-000001_work_set_onboarding/up.sql"
        ))
        .unwrap();
    }
    #[test]
    fn defaults_require_a_choice_and_first_login_is_atomic() {
        let mut c = database();
        assert_eq!(defaults().len(), 3);
        for id in [None, Some("invalid".into())] {
            assert!(
                resolve(
                    &mut c,
                    1,
                    &Choice {
                        default_id: id,
                        invitation_id: None,
                        passcode: None
                    }
                )
                .is_err()
            );
        }
        for (user, s) in (7..=9).zip(defaults()) {
            let source = resolve(
                &mut c,
                1,
                &Choice {
                    default_id: Some(s.revision.clone()),
                    invitation_id: None,
                    passcode: None,
                },
            )
            .unwrap();
            assert_eq!(source.tag.as_deref(), Some("onboarding-default"));
            reserve(&mut c, 1, user, &source).unwrap();
            assert!(!finish(&mut c, 2, user).unwrap());
            assert!(finish(&mut c, 1, user).unwrap());
            assert!(!finish(&mut c, 1, user).unwrap());
            let drafts = drafts::get_drafts_for_user(&mut c, user, 1).unwrap();
            assert_eq!(drafts.len(), 1);
            assert_eq!(drafts[0].title, s.title);
            assert_eq!(drafts[0].doc_type, DocType::EnterWorkspace);
        }
    }
    #[test]
    fn ledger_failure_rolls_back_and_login_can_retry() {
        let mut c = database();
        reserve(&mut c, 1, 7, &defaults()[0]).unwrap();
        c.batch_execute(
            "CREATE TRIGGER fail_event BEFORE INSERT ON flow_events
            BEGIN SELECT RAISE(ABORT, 'test rollback'); END;",
        )
        .unwrap();
        assert!(finish(&mut c, 1, 7).is_err());
        assert!(
            drafts::get_drafts_for_user(&mut c, 7, 1)
                .unwrap()
                .is_empty()
        );
        c.batch_execute("DROP TRIGGER fail_event;").unwrap();
        assert!(finish(&mut c, 1, 7).unwrap());
        let row = binding(&mut c, 1, 7).unwrap().unwrap();
        let document = row.recipient_document.unwrap();
        let head = draft_revisions::document_head(&mut c, &document).unwrap();
        let draft = drafts::get_draft(&mut c, head).unwrap();
        let tree: Value = serde_json::from_str(draft.details.as_deref().unwrap()).unwrap();
        assert_eq!(
            tree["commits"][0]["startingEnterId"],
            tree["entries"][0]["id"]
        );
        assert_eq!(tree["commits"][0]["results"][0]["status"], "");
        assert_eq!(tree["entries"][0]["status"], "In Progress");
        assert_eq!(draft.meta.unwrap().0["onboarding"], true);
        assert!(!finish(&mut c, 1, 7).unwrap());
        assert_eq!(
            binding(&mut c, 1, 7)
                .unwrap()
                .unwrap()
                .recipient_document
                .unwrap(),
            document
        );
    }
    #[test]
    fn invitation_requires_both_credentials_and_pins_instructions() {
        let mut c = database();
        let tree = json!({"entries":[{"id":1,"interest":"Watch","notes":"Count birds"},{"id":2,"interest":"private"}],"commits":[{"id":"a","startingEnterId":1,"results":[{"entryId":1,"notes":"private"}]}]});
        let payload=serde_json::from_value(json!({"doc_type":"enter_workspace","title":"Birds","submitted_by":7,"host_id":1,"body_md":"","status":"draft","details":tree.to_string()})).unwrap();
        let draft = DraftService::create_draft(&mut c, &payload).unwrap();
        let rev = draft_revisions::metadata(&mut c, draft.id).unwrap();
        let share = Share {
            document: rev.document_id,
            revision: rev.revision_id,
            work_set: "a".into(),
        };
        assert!(snapshot(&mut c, 1, 8, &share).is_err());
        let s = snapshot(&mut c, 1, 7, &share).unwrap();
        assert_eq!(s.instructions, ["Watch\nCount birds"]);
        let id = s.invitation_id.clone().unwrap();
        diesel::sql_query(
            "INSERT INTO onboarding_invitations(id,host_id,source,passcode_hash) VALUES (?,1,?,?)",
        )
        .bind::<Text, _>(&id)
        .bind::<Text, _>(json!(s).to_string())
        .bind::<Text, _>(bcrypt::hash("good", 4).unwrap())
        .execute(&mut c)
        .unwrap();
        let mut choice = Choice {
            default_id: None,
            invitation_id: Some(id.clone()),
            passcode: None,
        };
        assert!(resolve(&mut c, 1, &choice).is_err());
        choice.passcode = Some("bad".into());
        assert!(resolve(&mut c, 1, &choice).is_err());
        choice.passcode = Some("good".into());
        assert!(resolve(&mut c, 2, &choice).is_err());
        let mut changed = payload;
        changed.details = Some(tree.to_string().replace("Count birds", "Changed"));
        draft_revisions::append(&mut c, draft.id, &changed, 7, "edit").unwrap();
        let pinned = resolve(&mut c, 1, &choice).unwrap();
        assert_eq!(pinned.instructions, s.instructions);
        reserve(&mut c, 1, 8, &pinned).unwrap();
        assert!(finish(&mut c, 1, 8).unwrap());
        assert!(!finish(&mut c, 1, 8).unwrap());
        let events = crate::schema::flow_events::table
            .filter(crate::schema::flow_events::resource_type.eq("work_set_started"))
            .select(crate::schema::flow_events::details)
            .load::<JsonField>(&mut c)
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0["entry_path"], "invitation");
        assert_eq!(events[0].0["invitation_id"], id);
        assert_eq!(events[0].0["source_revision"], share.revision);
    }

    #[actix_web::test]
    async fn member_registration_requires_verification_before_first_login() {
        use crate::middleware::host::HostInfo;
        use actix_web::{App, HttpMessage, test};
        use diesel::r2d2::{ConnectionManager, Pool};
        use std::rc::Rc;
        let pool = Pool::builder()
            .max_size(1)
            .build(ConnectionManager::<SqliteConnection>::new(":memory:"))
            .unwrap();
        {
            let mut c = pool.get().unwrap();
            c.batch_execute("CREATE TABLE hosts(id INTEGER PRIMARY KEY,active BOOLEAN NOT NULL DEFAULT 1);
                CREATE TABLE users(id INTEGER PRIMARY KEY,username TEXT UNIQUE,email TEXT UNIQUE,
                    password_hash TEXT,created_at TIMESTAMP,profile_picture TEXT,user_details TEXT NOT NULL DEFAULT '{}');
                CREATE TABLE roles(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
                INSERT INTO roles VALUES(1,'member');
                CREATE TABLE memberships(id INTEGER PRIMARY KEY,user_id INTEGER,role_id INTEGER,host_id INTEGER,
                    active BOOLEAN,created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP,ended_at TIMESTAMP);").unwrap();
            c.batch_execute(include_str!(
                "../../migrations/2025-12-19-213957_user_token/up.sql"
            ))
            .unwrap();
            install(&mut c);
            c.batch_execute(include_str!(
                "../../migrations/2026-11-22-000002_meshcore_invites/up.sql"
            ))
            .unwrap();
        }
        // Development settings have an empty SMTP sender, so no email leaves this test.
        let data = web::Data::new(AppState {
            db_pool: pool.clone(),
            hb: Default::default(),
            settings: Default::default(),
            rate_limiter: Default::default(),
        });
        let app = test::init_service(App::new().app_data(data).service(
            web::scope("/api/auth").service(crate::routes::authentication::scope(&RoutePath::new(
                &["/api", "auth"],
            ))),
        ))
        .await;
        let request = |req: test::TestRequest| {
            let req = req.to_request();
            req.extensions_mut().insert(HostContext(Rc::new(HostInfo {
                id: 1,
                slug: "member".into(),
                host_name: SITE.into(),
                display_name: "Test".into(),
                base_url: format!("https://{SITE}"),
            })));
            req
        };
        let mut body =
            json!({"username":"newmember","email":"join@example.org","password":"a test password"});
        let register = |body: &Value| {
            request(
                test::TestRequest::post()
                    .uri("/api/auth/register")
                    .set_json(body),
            )
        };
        assert_eq!(
            test::call_service(&app, register(&body)).await.status(),
            400
        );
        for choice in [
            json!({"invitation_id":Uuid::new_v4().to_string()}),
            json!({"passcode":"not-enough"}),
            json!({"default_id":"tree-v1","invitation_id":"invalid","passcode":"wrong"}),
        ] {
            body["onboarding"] = choice;
            assert_eq!(
                test::call_service(&app, register(&body)).await.status(),
                400
            );
        }
        let choices: Value = test::call_and_read_body_json(
            &app,
            request(test::TestRequest::get().uri("/api/auth/onboarding/defaults")),
        )
        .await;
        assert_eq!(choices.as_array().unwrap().len(), 3);
        body["onboarding"] = json!({"default_id":choices[1]["revision"]});
        assert_eq!(
            test::call_service(&app, register(&body)).await.status(),
            200
        );
        let login = || {
            request(
                test::TestRequest::post()
                    .uri("/api/auth/login")
                    .set_form([("username", "newmember"), ("password", "a test password")]),
            )
        };
        assert!(
            !test::call_service(&app, login())
                .await
                .status()
                .is_success()
        );
        let (user, token) = {
            let mut c = pool.get().unwrap();
            let user = crate::models::users::get_user_by_username(&mut c, "newmember")
                .unwrap()
                .id;
            assert!(
                binding(&mut c, 1, user)
                    .unwrap()
                    .unwrap()
                    .recipient_document
                    .is_none()
            );
            let token = crate::models::user_token::create_user_token(
                &mut c,
                user,
                crate::types::TokenPurpose::VerifyAccount,
                60,
            )
            .unwrap();
            (user, token)
        };
        let verify = || request(test::TestRequest::get().uri(&format!("/api/auth/token/{token}")));
        assert_eq!(
            test::call_service(&app, verify())
                .await
                .headers()
                .get("location")
                .unwrap(),
            "/join/?verified=1"
        );
        assert_eq!(
            test::call_service(&app, verify())
                .await
                .headers()
                .get("location")
                .unwrap(),
            "/join/?error=invalid_or_expired_token"
        );
        for first in [true, false] {
            let result: Value = test::call_and_read_body_json(&app, login()).await;
            assert_eq!(result["onboarded"], first);
        }
        let mut c = pool.get().unwrap();
        let docs = drafts::get_drafts_for_user(&mut c, user, 1).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].title, "Sit with a Tree");
    }
}
