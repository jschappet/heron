//! Public invitation snapshots. Public URLs never carry account credentials.
use super::{RoutePath, register};
use crate::types::method::Method;
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::{
        draft_revisions,
        drafts::{Draft, NewDraft},
        users,
    },
    services::ledger_service::LedgerService,
    types::{DocType, JsonField, MemberRole},
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpResponse, Scope, web};
use diesel::{
    prelude::*,
    sql_types::{Integer, Nullable, Text},
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(QueryableByName)]
struct Invitation {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Integer)]
    host_id: i32,
    #[diesel(sql_type=Integer)]
    sender_id: i32,
    #[diesel(sql_type=Integer)]
    recipient_id: i32,
    #[diesel(sql_type=Text)]
    invitation_document: String,
    #[diesel(sql_type=Text)]
    experiment_document: String,
    #[diesel(sql_type=Text)]
    title: String,
    #[diesel(sql_type=Text)]
    body: String,
    #[diesel(sql_type=Nullable<Text>)]
    preview_description: Option<String>,
    #[diesel(sql_type=Nullable<Text>)]
    preview_image: Option<String>,
    #[diesel(sql_type=Text)]
    sender_name: String,
    #[diesel(sql_type=Text)]
    status: String,
    #[diesel(sql_type=Text)]
    delivery: String,
    #[diesel(sql_type=Nullable<Text>)]
    experiment_id: Option<String>,
    #[diesel(sql_type=Nullable<Text>)]
    setup_hash: Option<String>,
}
fn lookup(conn: &mut SqliteConnection, id: &str, host: i32) -> Result<Invitation, AppError> {
    // UUIDs are unguessable share links; host boundaries still apply.
    Uuid::parse_str(id).map_err(|_| AppError::NotFound("Invitation not found".into()))?;
    Ok(
        diesel::sql_query("SELECT * FROM member_invitations WHERE id=? AND host_id=?")
            .bind::<Text, _>(id)
            .bind::<Integer, _>(host)
            .get_result(conn)?,
    )
}
fn member(auth: &AuthContext, host: i32) -> Result<(), AppError> {
    Ok(require_role_for_host(
        auth,
        host,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?)
}
fn owned(
    conn: &mut SqliteConnection,
    document: &str,
    user: i32,
    host: i32,
    kind: DocType,
) -> Result<Draft, AppError> {
    let head = draft_revisions::document_head(conn, document)?;
    let draft = crate::models::drafts::get_draft(conn, head)?;
    if draft.host_id != host
        || draft.submitted_by != user
        || draft.status == "deleted"
        || draft.doc_type != kind
    {
        return Err(AppError::NotFound("Content not found".into()));
    }
    Ok(draft)
}
fn ledger(
    conn: &mut SqliteConnection,
    invite: &Invitation,
    actor: i32,
    action: &str,
) -> Result<(), AppError> {
    let entity = LedgerService::get_user_entity_id(conn, invite.host_id, actor)?;
    let now = chrono::Utc::now().naive_utc();
    // A document endpoint keeps these events out of legacy public ledger readers.
    let event = crate::models::flow_events::NewFlowEvent {
        id: Uuid::new_v4().to_string(),
        timestamp: now,
        recorded_at: now,
        from_entity: entity.clone(),
        to_entity: invite.invitation_document.clone(),
        host_id: invite.host_id,
        resource_type: action.into(),
        quantity_value: 1.,
        quantity_unit: "count".into(),
        notes: None,
        details: JsonField(
            json!({"invitation_id":invite.id,"recipient_entity":LedgerService::get_user_entity_id(conn,invite.host_id,invite.recipient_id)?}),
        ),
        created_by: entity,
    };
    diesel::insert_into(crate::schema::flow_events::table)
        .values(event)
        .execute(conn)?;
    Ok(())
}
fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
#[derive(Deserialize)]
struct SendInvitation {
    document_id: Uuid,
    experiment_id: Uuid,
    email: String,
    title: Option<String>,
    description: Option<String>,
    image: Option<String>,
}
#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type=diesel::sql_types::BigInt)]
    count: i64,
}

async fn send(
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
    input: web::Json<SendInvitation>,
) -> Result<HttpResponse, AppError> {
    member(&auth, host.0.id)?;
    let address = input.email.trim().to_ascii_lowercase();
    let mailbox = address
        .parse::<lettre::Address>()
        .map_err(|_| AppError::BadRequest("Enter a valid email address".into()))?;
    if address.len() > 254 {
        return Err(AppError::BadRequest("Email address is too long".into()));
    }
    let preview_image = super::member_shares::photo(&host.0.base_url, input.image.as_deref())?;
    if input
        .title
        .as_ref()
        .is_some_and(|t| t.chars().count() > 180)
    {
        return Err(AppError::BadRequest(
            "Keep the invitation title under 180 characters".into(),
        ));
    }
    if input
        .description
        .as_ref()
        .is_some_and(|d| d.chars().count() > 300)
    {
        return Err(AppError::BadRequest(
            "Keep the preview description under 300 characters".into(),
        ));
    }
    let mut conn = data.db_conn()?;
    let (invite,setup)=conn.immediate_transaction::<_,AppError,_>(|conn|{
        let draft=owned(conn,&input.document_id.to_string(),auth.user_id,host.0.id,DocType::Invitation)?;
        let experiment=owned(conn,&input.experiment_id.to_string(),auth.user_id,host.0.id,DocType::Experiment)?;
        let parent=input.experiment_id.to_string();
        let belongs=draft.meta.as_ref().and_then(|m|m.0.get("links")).and_then(|v|v.as_array()).is_some_and(|links|links.iter().any(|l| l["relation"]=="part_of" && l["targets"].as_array().is_some_and(|targets|targets.iter().any(|t|t["document_id"]==parent))));
        if !belongs || draft.body_md.trim().is_empty(){return Err(AppError::BadRequest("Save an invitation for this experiment first".into()));}
        let purpose=draft.meta.as_ref().and_then(|m|m.0.get("invitation")).and_then(|i|i.get("purpose")).and_then(|v|v.as_str()).unwrap_or("collaboration");
        crate::models::role_groups::ensure(conn,&parent,&input.document_id.to_string(),host.0.id,auth.user_id,purpose)?;
        let count=diesel::sql_query("SELECT COUNT(*) AS count FROM member_invitations WHERE sender_id=? AND attempted_at>datetime('now','-1 hour')")
            .bind::<Integer,_>(auth.user_id).get_result::<Count>(conn)?.count;
        if count>=20 {return Err(AppError::BadRequest("Invitation limit reached. Please try again later.".into()));}
        use crate::schema::users::dsl as u;
        let recipient=u::users.filter(diesel::dsl::sql::<diesel::sql_types::Bool>("lower(email)=").bind::<Text,_>(&address)).first::<users::User>(conn).optional()?;
        let recipient=match recipient {Some(user)=>user,None=>users::create_user(conn,&address,Some(&address))?};
        if recipient.id==auth.user_id {return Err(AppError::BadRequest("Invite someone other than yourself".into()));}
        let sender=users::get_user(conn,auth.user_id)?;
        let sender_name=sender.user_details.0.get("display_name").and_then(|v|v.as_str()).unwrap_or(&sender.username);
        let document=input.document_id.to_string();
        let existing=diesel::sql_query("SELECT * FROM member_invitations WHERE host_id=? AND invitation_document=? AND recipient_id=?")
            .bind::<Integer,_>(host.0.id).bind::<Text,_>(&document).bind::<Integer,_>(recipient.id).get_result::<Invitation>(conn).optional()?;
        let id=if let Some(existing)=existing {
            if existing.delivery=="sent" {return Ok((existing,None));}
            let recent=diesel::sql_query("SELECT COUNT(*) AS count FROM member_invitations WHERE id=? AND attempted_at>datetime('now',CASE WHEN delivery='sending' THEN '-10 minutes' ELSE '-1 minute' END)")
                .bind::<Text,_>(&existing.id).get_result::<Count>(conn)?.count;
            if recent>0 {return Err(AppError::Conflict("Please wait before retrying this invitation".into()));}
            existing.id
        } else {
            let id=Uuid::new_v4().to_string();
            diesel::sql_query("INSERT INTO member_invitations(id,host_id,sender_id,recipient_id,invitation_document,experiment_document,title,body,sender_name,preview_description,preview_image) VALUES (?,?,?,?,?,?,?,?,?,?,?)")
                .bind::<Text,_>(&id).bind::<Integer,_>(host.0.id).bind::<Integer,_>(auth.user_id).bind::<Integer,_>(recipient.id)
                .bind::<Text,_>(&document).bind::<Text,_>(&parent).bind::<Text,_>(input.title.as_deref().filter(|t|!t.trim().is_empty()).unwrap_or(&experiment.title)).bind::<Text,_>(&draft.body_md).bind::<Text,_>(sender_name).bind::<Text,_>(description(&draft.body_md,input.description.as_deref())).bind::<Text,_>(&preview_image).execute(conn)?;
            let invite=lookup(conn,&id,host.0.id)?;
            ledger(conn,&invite,auth.user_id,"invitation_created")?;
            id
        };
        let setup=if purpose!="feedback" && !recipient.is_active && recipient.password_hash.is_empty(){Some(Uuid::new_v4().to_string())}else{None};
        diesel::sql_query("UPDATE member_invitations SET delivery='sending',attempted_at=CURRENT_TIMESTAMP,setup_hash=?,setup_expires=datetime('now','+7 days') WHERE id=?")
            .bind::<Nullable<Text>,_>(setup.as_ref().map(|v|hash(v))).bind::<Text,_>(&id).execute(conn)?;
        Ok((lookup(conn,&id,host.0.id)?,setup))
    })?;
    let url = format!(
        "{}/api/invitations/{}/share",
        host.0.base_url.trim_end_matches('/'),
        invite.id
    );
    if invite.delivery == "sent" {
        return Ok(HttpResponse::Ok().json(json!({"id":invite.id,"url":url,"delivery":"sent"})));
    }
    let setup_text = setup
        .map(|token| format!("\n\nSet up your account (expires in 7 days):\n{url}#setup={token}"))
        .unwrap_or_default();
    let body = format!(
        "{} invites you to explore: {}\n\n{}\n\nView the invitation:\n{}{}\n\nThe invitation link can be shared. Keep your account setup link private.",
        invite.sender_name, invite.title, invite.body, url, setup_text
    );
    let settings = data.settings.clone();
    drop(conn);
    let outcome = web::block(move || -> Result<(), String> {
        use lettre::{
            Message, SmtpTransport, Transport, transport::smtp::authentication::Credentials,
        };
        let from = if settings.email.smtp_from_email.trim().is_empty() {
            &settings.smtp.username
        } else {
            &settings.email.smtp_from_email
        };
        let email = Message::builder()
            .from(from.parse().map_err(|_| "Email sender is not configured")?)
            .to(lettre::message::Mailbox::new(None, mailbox))
            .subject("An invitation to a RAFT experiment")
            .body(body)
            .map_err(|e| e.to_string())?;
        SmtpTransport::relay(&settings.smtp.server)
            .map_err(|e| e.to_string())?
            .port(settings.smtp.port)
            .timeout(Some(std::time::Duration::from_secs(30)))
            .credentials(Credentials::new(
                settings.smtp.username,
                settings.smtp.password,
            ))
            .build()
            .send(&email)
            .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await;
    let sent = matches!(outcome, Ok(Ok(())));
    let mut conn = data.db_conn()?;
    conn.immediate_transaction::<_, AppError, _>(|conn| {
        diesel::sql_query("UPDATE member_invitations SET delivery=? WHERE id=?")
            .bind::<Text, _>(if sent { "sent" } else { "failed" })
            .bind::<Text, _>(&invite.id)
            .execute(conn)?;
        ledger(
            conn,
            &invite,
            auth.user_id,
            if sent {
                "invitation_emailed"
            } else {
                "invitation_email_failed"
            },
        )
    })?;
    if !sent {
        log::error!("Invitation email failed: {:?}", outcome);
        return Err(AppError::Internal(
            "The invitation was recorded, but email delivery failed. Try sending again.".into(),
        ));
    }
    Ok(HttpResponse::Ok().json(json!({"id":invite.id,"url":url,"delivery":"sent"})))
}

async fn view(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: Option<AuthContext>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let invite = lookup(&mut conn, &id, host.0.id)?;
    let recipient = auth
        .as_ref()
        .is_some_and(|a| a.user_id == invite.recipient_id);
    let follows = if let Some(auth) = auth.as_ref() {
        diesel::sql_query("SELECT COUNT(*) AS count FROM invitation_follow_requests WHERE invitation_id=? AND user_id=?").bind::<Text,_>(&invite.id).bind::<Integer,_>(auth.user_id).get_result::<Count>(&mut conn)?.count>0
    } else {
        false
    };
    let group=crate::models::role_groups::invitation_group(&mut conn,&invite.invitation_document,host.0.id)?;
    let purpose=group.as_ref().map(|g|g.role.as_str()).unwrap_or("collaboration");
    #[derive(QueryableByName)] struct ShareId{#[diesel(sql_type=Text)] id:String}
    let response_share_id=if purpose=="feedback"{diesel::sql_query("SELECT id FROM member_shares WHERE document_id=? AND host_id=? AND active=1").bind::<Text,_>(&invite.invitation_document).bind::<Integer,_>(host.0.id).get_result::<ShareId>(&mut conn).optional()?.map(|s|s.id)}else{None};
    let joined=if let(Some(a),Some(g))=(auth.as_ref(),group.as_ref()){crate::models::role_groups::memberships(&mut conn,&invite.experiment_document,host.0.id,a.user_id)?.contains(&g.id)}else{false};
    Ok(HttpResponse::Ok().insert_header(("Cache-Control","no-store")).json(json!({
        "id":invite.id,"purpose":purpose,"response_share_id":response_share_id,"title":invite.title,"body":invite.body,"sender_name":invite.sender_name,
        "description":description(&invite.body,invite.preview_description.as_deref()),"image":super::member_shares::photo(&host.0.base_url,invite.preview_image.as_deref())?,
        "url":super::member_shares::absolute(&host.0.base_url,&format!("/api/invitations/{}/share",invite.id))?,
        "is_recipient":recipient,"is_sender":auth.as_ref().is_some_and(|a|a.user_id==invite.sender_id),
        "viewer_url":if joined{Some(format!("/view/?id={}",invite.experiment_document))}else{None},"status":if recipient{Some(invite.status)}else{None},"experiment_id":if recipient{invite.experiment_id}else{None},"following_requested":follows
    })))
}
fn description(body: &str, custom: Option<&str>) -> String {
    let text = custom
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            body.lines()
                .filter(|line| !line.trim_start().starts_with('#'))
                .collect::<Vec<_>>()
                .join(" ")
        });
    let plain = text
        .replace(['*', '`', '_'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let plain = if plain.is_empty() {
        "An invitation to explore your own small experiment with company and shared learning."
            .to_owned()
    } else {
        plain
    };
    plain.chars().take(300).collect()
}
async fn share_preview(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let invite = lookup(&mut conn, &id, host.0.id)?;
    let image = super::member_shares::photo(&host.0.base_url, invite.preview_image.as_deref())?;
    super::member_shares::invitation_preview(
        &invite.title,
        &description(&invite.body, invite.preview_description.as_deref()),
        &image,
        &host.0.base_url,
        &invite.id,
    )
}
#[derive(Deserialize)]
struct Respond {
    action: String,
    title: Option<String>,
    relationship: Option<String>,
}
async fn respond(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: AuthContext,
    input: web::Json<Respond>,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    let result=conn.immediate_transaction::<_,AppError,_>(|conn|{
        let invite=lookup(conn,&id,host.0.id)?;
        if invite.recipient_id!=auth.user_id {return Err(AppError::Unauthorized);}
        if !matches!(input.action.as_str(),"accept"|"decline") {return Err(AppError::BadRequest("Choose accept or decline".into()));}
        if invite.status!="pending" {
            if (invite.status=="accepted")!=(input.action=="accept"){return Err(AppError::Conflict("You have already responded to this invitation".into()));}
            return Ok(json!({"status":invite.status,"experiment_id":invite.experiment_id}));
        }
        let group=crate::models::role_groups::invitation_group(conn,&invite.invitation_document,host.0.id)?
            .ok_or_else(||AppError::BadRequest("This test invitation predates role groups. Create a new invitation.".into()))?;
        if !group.active{return Err(AppError::BadRequest("This invitation is closed.".into()));}
        if group.role=="feedback"&&input.action=="accept"{return Err(AppError::BadRequest("Use the feedback form to respond; feedback does not create membership.".into()));}
        let mut experiment_id=None;
        if input.action=="accept" {
            crate::models::memberships::ensure_initial_membership(conn,auth.user_id,host.0.id)?;
            // Respect previous revocations, even though acceptance grants first-time membership.
            let memberships=crate::models::memberships::get_memberships_for_user(conn,auth.user_id)?;
            if !memberships.iter().any(|m|m.host_id==host.0.id&&m.active){return Err(AppError::Unauthorized);}
            crate::models::role_groups::join(conn,&group,host.0.id,auth.user_id,Some(&invite.id))?;
            if group.role=="collaboration" && (input.title.is_some()||input.relationship.is_some()) {
            let relation=match input.relationship.as_deref(){Some("with")=>"alongside",Some("from")|None=>"grew_from",_=>return Err(AppError::BadRequest("Choose from or with this experiment".into()))};
            let title=input.title.as_deref().unwrap_or(&invite.title).trim();
            if title.is_empty()||title.len()>180 {return Err(AppError::BadRequest("Give your experiment a name (up to 180 characters)".into()));}
            let payload:NewDraft=serde_json::from_value(json!({"doc_type":"experiment","title":title,"body_md":"","host_id":host.0.id,"submitted_by":auth.user_id,"status":"draft",
                "meta":{"workspace_version":1,"links":[{"relation":relation,"targets":[{"document_id":invite.experiment_document,"title":invite.title}]}]}}))
                .map_err(|e|AppError::Internal(e.to_string()))?;
            diesel::insert_into(crate::schema::drafts::table).values(&payload).execute(conn)?;
            let draft=crate::schema::drafts::table.order(crate::schema::drafts::id.desc()).first::<Draft>(conn)?;
            draft_revisions::register(conn,&draft)?;
            experiment_id=Some(draft_revisions::metadata(conn,draft.id)?.document_id);
            }
        }
        let status=if input.action=="accept"{"accepted"}else{"declined"};
        diesel::sql_query("UPDATE member_invitations SET status=?,experiment_id=? WHERE id=?")
            .bind::<Text,_>(status).bind::<Nullable<Text>,_>(&experiment_id).bind::<Text,_>(&invite.id).execute(conn)?;
        ledger(conn,&invite,auth.user_id,if input.action=="accept"{"invitation_accepted"}else{"invitation_declined"})?;
        Ok(json!({"status":status,"experiment_id":experiment_id}))
    })?;
    Ok(HttpResponse::Ok().json(result))
}
async fn follow(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: AuthContext,
) -> Result<HttpResponse, AppError> {
    let mut conn = data.db_conn()?;
    conn.immediate_transaction::<_,AppError,_>(|conn|{
        let invite=lookup(conn,&id,host.0.id)?;
        if invite.sender_id==auth.user_id {return Err(AppError::BadRequest("This is your invitation".into()));}
        let inserted=diesel::sql_query("INSERT INTO invitation_follow_requests(invitation_id,user_id) VALUES (?,?) ON CONFLICT DO NOTHING")
            .bind::<Text,_>(&invite.id).bind::<Integer,_>(auth.user_id).execute(conn)?;
        if inserted>0 {ledger(conn,&invite,auth.user_id,"invitation_follow_requested")?;}
        Ok(())
    })?;
    Ok(HttpResponse::Ok().json(json!({"following_requested":true})))
}
#[derive(Deserialize)]
struct Setup {
    token: String,
    password: String,
}
async fn setup(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    input: web::Json<Setup>,
) -> Result<HttpResponse, AppError> {
    if input.password.len() < 12 || input.password.len() > 72 {
        return Err(AppError::BadRequest(
            "Use a password between 12 and 72 bytes".into(),
        ));
    }
    let mut conn = data.db_conn()?;
    let username=conn.immediate_transaction::<_,AppError,_>(|conn|{
        let invite=lookup(conn,&id,host.0.id)?;
        if invite.setup_hash.as_deref()!=Some(hash(&input.token).as_str()) {return Err(AppError::BadRequest("Invalid or expired account setup link".into()));}
        let valid=diesel::sql_query("SELECT COUNT(*) AS count FROM member_invitations WHERE id=? AND setup_expires>CURRENT_TIMESTAMP")
            .bind::<Text,_>(&invite.id).get_result::<Count>(conn)?.count;
        let user=users::get_user(conn,invite.recipient_id)?;
        if valid==0||user.is_active||!user.password_hash.is_empty(){return Err(AppError::BadRequest("Invalid or expired account setup link".into()));}
        users::set_password(conn,user.id,&input.password)?;
        users::activate_user(conn,user.id)?;
        crate::models::memberships::ensure_initial_membership(conn,user.id,host.0.id)?;
        diesel::sql_query("UPDATE member_invitations SET setup_hash=NULL WHERE recipient_id=?").bind::<Integer,_>(user.id).execute(conn)?;
        Ok(user.username)
    })?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"username":username})))
}
#[derive(QueryableByName, serde::Serialize)]
struct DeliveryRow {
    #[diesel(sql_type=Text)]
    id: String,
    #[diesel(sql_type=Text)]
    email: String,
    #[diesel(sql_type=Text)]
    status: String,
    #[diesel(sql_type=Text)]
    delivery: String,
    #[diesel(sql_type=Text)]
    title: String,
    #[diesel(sql_type=Nullable<Text>)]
    description: Option<String>,
}
#[derive(QueryableByName, serde::Serialize)]
struct FollowRow {
    #[diesel(sql_type=Text)]
    name: String,
    #[diesel(sql_type=Text)]
    email: String,
}
async fn sent_invitations(
    data: web::Data<AppState>,
    host: HostContext,
    id: web::Path<String>,
    auth: AuthContext,
) -> Result<HttpResponse, AppError> {
    member(&auth, host.0.id)?;
    let mut conn = data.db_conn()?;
    owned(&mut conn, &id, auth.user_id, host.0.id, DocType::Invitation)?;
    let invitations=diesel::sql_query("SELECT i.id,u.email,i.status,i.delivery,i.title,i.preview_description AS description FROM member_invitations i JOIN users u ON u.id=i.recipient_id WHERE i.invitation_document=? AND i.host_id=? AND i.sender_id=? ORDER BY i.created_at DESC")
        .bind::<Text,_>(&*id).bind::<Integer,_>(host.0.id).bind::<Integer,_>(auth.user_id).load::<DeliveryRow>(&mut conn)?;
    let followers=diesel::sql_query("SELECT DISTINCT COALESCE(json_extract(u.user_details,'$.display_name'),u.username) AS name,u.email FROM invitation_follow_requests f JOIN member_invitations i ON i.id=f.invitation_id JOIN users u ON u.id=f.user_id WHERE i.invitation_document=? AND i.host_id=? AND i.sender_id=?")
        .bind::<Text,_>(&*id).bind::<Integer,_>(host.0.id).bind::<Integer,_>(auth.user_id).load::<FollowRow>(&mut conn)?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "no-store"))
        .json(json!({"invitations":invitations,"followers":followers})))
}
pub fn scope(path: &RoutePath) -> Scope {
    web::scope("")
        .service(register(
            "invitation_share_preview",
            Method::GET,
            path.as_str(),
            "{id}/share",
            share_preview,
            MemberRole::Public,
        ))
        .service(register(
            "invitation_sent",
            Method::GET,
            path.as_str(),
            "sent/{id}",
            sent_invitations,
            MemberRole::Member,
        ))
        .service(register(
            "invitation_send",
            Method::POST,
            path.as_str(),
            "send",
            send,
            MemberRole::Member,
        ))
        .service(register(
            "invitation_view",
            Method::GET,
            path.as_str(),
            "{id}",
            view,
            MemberRole::Public,
        ))
        .service(register(
            "invitation_respond",
            Method::POST,
            path.as_str(),
            "{id}/respond",
            respond,
            MemberRole::Public,
        ))
        .service(register(
            "invitation_follow",
            Method::POST,
            path.as_str(),
            "{id}/follow",
            follow,
            MemberRole::Public,
        ))
        .service(register(
            "invitation_setup",
            Method::POST,
            path.as_str(),
            "{id}/setup",
            setup,
            MemberRole::Public,
        ))
}

/// Public invitation snapshots are the readable original for another member's private experiment.
pub(crate) fn attach_original_links(
    conn: &mut SqliteConnection,
    user: i32,
    host: i32,
    references: &mut [serde_json::Value],
) -> Result<(), AppError> {
    let invitations=diesel::sql_query("SELECT * FROM member_invitations WHERE host_id=? AND recipient_id=? AND status='accepted' AND experiment_id IS NOT NULL")
  .bind::<Integer,_>(host).bind::<Integer,_>(user).load::<Invitation>(conn)?;
    for reference in references {
        if let Some(invite) = invitations.iter().find(|i| {
            reference["source"].as_str() == i.experiment_id.as_deref()
                && reference["target"]["document_id"].as_str()
                    == Some(i.experiment_document.as_str())
        }) {
            reference["target"]["invitation_id"] = json!(invite.id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{middleware::host::HostInfo, validator::MembershipContext};
    use diesel::{
        connection::SimpleConnection,
        r2d2::{ConnectionManager, Pool},
    };
    use std::{
        collections::HashMap,
        rc::Rc,
        sync::{Arc, Mutex},
    };
    struct Fixture {
        _file: tempfile::NamedTempFile,
        data: web::Data<AppState>,
        document: Uuid,
        experiment: Uuid,
    }
    fn fixture() -> Fixture {
        let file = tempfile::NamedTempFile::new().unwrap();
        let pool = Pool::builder()
            .max_size(3)
            .build(ConnectionManager::<SqliteConnection>::new(
                file.path().to_str().unwrap(),
            ))
            .unwrap();
        let mut conn = pool.get().unwrap();
        conn.batch_execute("PRAGMA foreign_keys=ON;
            CREATE TABLE hosts(id INTEGER PRIMARY KEY,active BOOLEAN NOT NULL DEFAULT 1);
            CREATE TABLE users(id INTEGER PRIMARY KEY AUTOINCREMENT,username TEXT NOT NULL UNIQUE DEFAULT '',email TEXT NOT NULL UNIQUE DEFAULT '',password_hash TEXT NOT NULL DEFAULT '',created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,profile_picture TEXT,user_details TEXT NOT NULL DEFAULT '{}',is_active BOOLEAN NOT NULL DEFAULT 0);
            INSERT INTO users(id,username,email,is_active) VALUES(7,'sender','sender@example.org',1),(8,'recipient','recipient@example.org',1),(9,'visitor','visitor@example.org',1);
            CREATE TABLE roles(id INTEGER PRIMARY KEY,name TEXT NOT NULL);
            INSERT INTO roles VALUES(1,'member');
            CREATE TABLE memberships(id INTEGER PRIMARY KEY,user_id INTEGER NOT NULL,role_id INTEGER NOT NULL,host_id INTEGER NOT NULL,active BOOLEAN NOT NULL,created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,ended_at TIMESTAMP);").unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-01-04-170231_drafts/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-02-28-153103_addHostIdDraft/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-05-000001_draft_revisions/up.sql"
        ))
        .unwrap();
        crate::test_support::db::install_draft_graph(&mut conn);
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-05-000003_member_invitations/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-05-000004_member_password_resets/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-11-06-000001_member_shares/up.sql"
        ))
        .unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-11-06-000002_share_responses/up.sql")).unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-11-06-000003_experiment_viewer/up.sql")).unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-11-06-000004_invitation_role_groups/up.sql")).unwrap();
        let experiment = Uuid::new_v4();
        let document = Uuid::new_v4();
        let payload:NewDraft=serde_json::from_value(json!({"doc_type":"experiment","title":"Seed experiment","body_md":"Private notes must not be shared","host_id":1,"submitted_by":7,"status":"draft","meta":{"workspace_version":1}})).unwrap();
        crate::services::draft_service::DraftService::create_draft_with_id(
            &mut conn,
            &payload,
            Some(experiment),
        )
        .unwrap();
        let payload:NewDraft=serde_json::from_value(json!({"doc_type":"invitation","title":"Join me","body_md":"Public invitation text","host_id":1,"submitted_by":7,"status":"draft","meta":{"links":[{"relation":"part_of","targets":[{"document_id":experiment.to_string()}]}]}})).unwrap();
        crate::services::draft_service::DraftService::create_draft_with_id(
            &mut conn,
            &payload,
            Some(document),
        )
        .unwrap();
        drop(conn);
        let data = web::Data::new(AppState {
            db_pool: pool,
            hb: Arc::new(handlebars::Handlebars::new()),
            settings: Default::default(),
            rate_limiter: Arc::new(Mutex::new(HashMap::new())),
        });
        Fixture {
            _file: file,
            data,
            document,
            experiment,
        }
    }
    fn host(id: i32) -> HostContext {
        HostContext(Rc::new(HostInfo {
            id,
            slug: "test".into(),
            host_name: "example.org".into(),
            display_name: "Test".into(),
            base_url: "https://example.org".into(),
        }))
    }
    fn auth(user_id: i32) -> AuthContext {
        AuthContext {
            user_id,
            memberships: vec![MembershipContext {
                host_id: 1,
                role: MemberRole::Member,
            }],
        }
    }
    async fn send_failed(f: &Fixture, email: &str) -> String {
        let result = send(
            f.data.clone(),
            auth(7),
            host(1),
            web::Json(SendInvitation {
                document_id: f.document,
                experiment_id: f.experiment,
                email: email.into(),
                title: None,
                description: None,
                image: None,
            }),
        )
        .await;
        assert!(matches!(result, Err(AppError::Internal(_)))); // No SMTP settings: no real mail is sent.
        let mut conn = f.data.db_conn().unwrap();
        diesel::sql_query("SELECT * FROM member_invitations LIMIT 1")
            .get_result::<Invitation>(&mut conn)
            .unwrap()
            .id
    }
    async fn body(response: HttpResponse) -> serde_json::Value {
        serde_json::from_slice(
            &actix_web::body::to_bytes(response.into_body())
                .await
                .unwrap(),
        )
        .unwrap()
    }
    #[actix_web::test]
    async fn send_creates_unverified_account_and_private_ledger_and_retries_reuse_it() {
        let f = fixture();
        let id = send_failed(&f, "  New.Person@Example.org ").await;
        let mut conn = f.data.db_conn().unwrap();
        let invite = lookup(&mut conn, &id, 1).unwrap();
        let user = users::get_user(&mut conn, invite.recipient_id).unwrap();
        assert_eq!(user.email, "new.person@example.org");
        assert!(!user.is_active);
        assert!(user.password_hash.is_empty());
        assert!(
            users::authenticate_user(&mut conn, user.username.clone(), "anything".into()).is_err()
        );
        assert!(invite.setup_hash.is_some());
        assert_eq!(invite.delivery, "failed");
        let events = crate::schema::flow_events::table
            .load::<crate::models::flow_events::FlowEvent>(&mut conn)
            .unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events.iter().filter(|e| e.to_entity == f.document.to_string()).count(),2);
        assert!(events.iter().any(|e|e.resource_type=="role_group_created"));
        assert!(
            crate::models::flow_events::get_flow_events(&mut conn)
                .unwrap()
                .is_empty()
        );
        assert!(lookup(&mut conn, &id, 2).is_err());
        conn.batch_execute(
            "UPDATE member_invitations SET attempted_at=datetime('now','-11 minutes')",
        )
        .unwrap();
        drop(conn);
        assert_eq!(send_failed(&f, "new.person@example.org").await, id);
        let mut conn = f.data.db_conn().unwrap();
        let count = diesel::sql_query("SELECT COUNT(*) AS count FROM member_invitations")
            .get_result::<Count>(&mut conn)
            .unwrap()
            .count;
        assert_eq!(count, 1);
        let public = body(
            view(f.data.clone(), host(1), web::Path::from(id.clone()), None)
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(public["body"], "Public invitation text");
        assert!(public["status"].is_null());
        let text = public.to_string();
        assert!(!text.contains("new.person"));
        assert!(!text.contains("Private notes"));
        assert!(!text.contains("setup_hash"));
        assert!(
            view(f.data.clone(), host(2), web::Path::from(id), None)
                .await
                .is_err()
        );
    }
    #[actix_web::test]
    async fn acceptance_is_recipient_only_atomic_and_repeatable() {
        let f = fixture();
        let id = send_failed(&f, "recipient@example.org").await;
        let request = || {
            web::Json(Respond {
                action: "accept".into(),
                title: Some("My own question".into()),
                relationship: Some("with".into()),
            })
        };
        assert!(
            respond(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                auth(9),
                request()
            )
            .await
            .is_err()
        );
        let first = body(
            respond(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                auth(8),
                request(),
            )
            .await
            .unwrap(),
        )
        .await;
        let second = body(
            respond(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                auth(8),
                request(),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(first, second);
        assert_eq!(first["status"], "accepted");
        let shared = body(super::super::experiment_viewer::collaborations(f.data.clone(), host(1), auth(8)).await.unwrap()).await;
        assert_eq!(shared, json!([{"document_id":f.experiment,"title":"Seed experiment"}]));

        use super::super::member_feed::{self, Location};
        for (host_id, user, expected) in [(1, 7, 1), (1, 8, 1), (1, 9, 0)] {
            let response = member_feed::get(
                f.data.clone(), auth(user), host(host_id),
                web::Json(serde_json::from_value::<Location>(json!({})).unwrap()),
            ).await.unwrap();
            let feed = body(response).await;
            assert_eq!(feed.as_array().unwrap().len(), expected);
            if expected == 1 {
                assert_eq!(feed[0]["kind"], "invitation_accepted");
            }
        }
        let mut conn = f.data.db_conn().unwrap();
        let doc = first["experiment_id"].as_str().unwrap();
        let draft = owned(&mut conn, doc, 8, 1, DocType::Experiment).unwrap();
        assert_eq!(draft.title, "My own question");
        assert_eq!(draft.body_md, "");
        assert_eq!(
            draft.meta.as_ref().unwrap().0["links"][0]["relation"],
            "alongside"
        );
        let count = diesel::sql_query("SELECT COUNT(*) AS count FROM drafts WHERE submitted_by=8")
            .get_result::<Count>(&mut conn)
            .unwrap()
            .count;
        assert_eq!(count, 1);
        assert!(draft.meta.as_ref().unwrap().0.get("started_at").is_none());
        assert!(
            respond(
                f.data.clone(),
                host(1),
                web::Path::from(id),
                auth(8),
                web::Json(Respond {
                    action: "decline".into(),
                    title: None,
                    relationship: None
                })
            )
            .await
            .is_err()
        );
    }
    #[actix_web::test]
    async fn feed_requires_publication_and_location_for_nearby_stories() {
        use crate::routes::{
            experiment_viewer::{self, Publish, Selection},
            member_feed::{self, Location},
        };
        let f = fixture();
        let root = f.experiment.to_string();
        let revision = {
            let mut conn = f.data.db_conn().unwrap();
            let draft: NewDraft = serde_json::from_value(json!({
                "doc_type": "story", "title": "A nearby story", "body_md": "Story text",
                "host_id": 1, "submitted_by": 7, "status": "draft",
                "meta": {
                    "links": [{"relation": "part_of", "targets": [{"document_id": root}]}],
                    "feed_location": {"latitude": 48.4, "longitude": -122.3}
                }
            })).unwrap();
            let draft = crate::services::draft_service::DraftService::create_draft(&mut conn, &draft).unwrap();
            draft_revisions::metadata(&mut conn, draft.id).unwrap()
        };
        let feed = |user, location| {
            member_feed::get(f.data.clone(), auth(user), host(1),
                web::Json(serde_json::from_value::<Location>(location).unwrap()))
        };
        let nearby = json!({"latitude": 48.5, "longitude": -122.3});
        assert_eq!(body(feed(9, nearby.clone()).await.unwrap()).await, json!([]));
        let map = |user| member_feed::experiment_map(web::Query::from_query("").unwrap(), f.data.clone(), auth(user), host(1));
        let read = |id: &str| member_feed::experiment_map(
            web::Query::from_query(&format!("story={id}")).unwrap(), f.data.clone(), auth(9), host(1));
        assert!(read(&revision.document_id).await.is_err());
        assert_eq!(body(map(9).await.unwrap()).await, json!([]));
        for audience in ["public", "private"] {
            experiment_viewer::publish(
                f.data.clone(), host(1), auth(7), web::Path::from(root.clone()),
                web::Json(Publish { sections: vec![Selection {
                    document_id: Uuid::parse_str(&revision.document_id).unwrap(),
                    revision_id: Uuid::parse_str(&revision.revision_id).unwrap(),
                    audience: audience.into(), group_ids: vec![],
                }] }),
            ).await.unwrap();
            let result = body(feed(9, nearby.clone()).await.unwrap()).await;
            assert_eq!(result.as_array().unwrap().len(), usize::from(audience == "public"));
            let map_places = body(map(9).await.unwrap()).await;
            assert_eq!(map_places.as_array().unwrap().len(), usize::from(audience == "public"));
            if audience != "public" {
                assert!(read(&revision.document_id).await.is_err());
            }
            if audience == "public" {
                let detail = body(read(&revision.document_id).await.unwrap()).await;
                assert_eq!(detail["body"], "Story text");
                assert!(detail.get("story_key").is_none());
                assert_eq!(map_places[0]["viewer_id"], root);
                assert_eq!(map_places[0]["latitude"], 48.4);
                assert!(map_places[0].get("metadata").is_none());
                assert_eq!(body(map(7).await.unwrap()).await[0]["is_mine"], true);
                assert_eq!(result[0]["title"], "A nearby story");
                assert!(result[0].get("metadata").is_none());
                assert_eq!(body(feed(7, json!({})).await.unwrap()).await[0]["kind"], "story");
                assert_eq!(body(feed(9, json!({})).await.unwrap()).await, json!([]));
                assert_eq!(body(feed(9, json!({"latitude": 47.0, "longitude": -122.3})).await.unwrap()).await, json!([]));
            }
        }
        let approved = {
            let mut conn = f.data.db_conn().unwrap();
            let payload: NewDraft = serde_json::from_value(json!({
                "doc_type": "experiment", "title": "Reviewed map story", "body_md": "Story",
                "host_id": 1, "submitted_by": 7,
                "meta": {"journey_version": 1, "latitude": 48.5, "longitude": -122.4}
            })).unwrap();
            let draft = crate::services::draft_service::DraftService::create_draft(&mut conn, &payload).unwrap();
            crate::models::drafts::approve_draft(&mut conn, draft.id, 8).unwrap()
        };
        let listed = body(map(9).await.unwrap()).await;
        let id = listed[0]["id"].as_str().unwrap();
        assert!(listed[0].get("public_story").is_none());
        assert_eq!(body(read(id).await.unwrap()).await["body"], "Story");
        {
            let mut conn = f.data.db_conn().unwrap();
            crate::models::drafts::deploy_draft(&mut conn, approved.id, 8).unwrap();
        }
        let map_places = body(map(9).await.unwrap()).await;
        assert_eq!(map_places[0]["title"], "Reviewed map story");
        assert_eq!(map_places[0]["longitude"], -122.4);
        assert_eq!(body(map(7).await.unwrap()).await[0]["is_mine"], true);
    }

    #[actix_web::test]
    async fn follow_requests_are_deduplicated_and_owner_can_see_them() {
        let f = fixture();
        let id = send_failed(&f, "recipient@example.org").await;
        for _ in 0..2 {
            follow(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                auth(9),
            )
            .await
            .unwrap();
        }
        let mut conn = f.data.db_conn().unwrap();
        let count=diesel::sql_query("SELECT COUNT(*) AS count FROM flow_events WHERE resource_type='invitation_follow_requested'").get_result::<Count>(&mut conn).unwrap().count;
        assert_eq!(count, 1);
        drop(conn);
        let overview = body(
            sent_invitations(
                f.data.clone(),
                host(1),
                web::Path::from(f.document.to_string()),
                auth(7),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(overview["followers"][0]["email"], "visitor@example.org");
        assert!(
            sent_invitations(
                f.data.clone(),
                host(1),
                web::Path::from(f.document.to_string()),
                auth(9)
            )
            .await
            .is_err()
        );
    }
    #[actix_web::test]
    async fn setup_requires_private_unexpired_token_and_cannot_be_replayed() {
        let f = fixture();
        let id = send_failed(&f, "new@example.org").await;
        let token = Uuid::new_v4().to_string();
        let mut conn = f.data.db_conn().unwrap();
        diesel::sql_query("UPDATE member_invitations SET setup_hash=?")
            .bind::<Text, _>(hash(&token))
            .execute(&mut conn)
            .unwrap();
        drop(conn);
        let request = |value: String| {
            web::Json(Setup {
                token: value,
                password: "a-long-new-password".into(),
            })
        };
        assert!(
            setup(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                request("bad".into())
            )
            .await
            .is_err()
        );
        assert!(
            setup(
                f.data.clone(),
                host(2),
                web::Path::from(id.clone()),
                request(token.clone())
            )
            .await
            .is_err()
        );
        let mut conn = f.data.db_conn().unwrap();
        conn.batch_execute(
            "UPDATE member_invitations SET setup_expires=datetime('now','-1 minute')",
        )
        .unwrap();
        drop(conn);
        assert!(
            setup(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                request(token.clone())
            )
            .await
            .is_err()
        );
        let mut conn = f.data.db_conn().unwrap();
        conn.batch_execute("UPDATE member_invitations SET setup_expires=datetime('now','+1 day')")
            .unwrap();
        drop(conn);
        let result = body(
            setup(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                request(token.clone()),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(result["username"], "new@example.org");
        assert!(
            setup(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                request(token)
            )
            .await
            .is_err()
        );
        let mut conn = f.data.db_conn().unwrap();
        let invite = lookup(&mut conn, &id, 1).unwrap();
        let user = users::get_user(&mut conn, invite.recipient_id).unwrap();
        assert!(user.is_active);
        assert!(bcrypt::verify("a-long-new-password", &user.password_hash).unwrap());
    }
    #[actix_web::test]
    async fn decline_creates_no_experiment_and_revocation_blocks_acceptance() {
        let f = fixture();
        let id = send_failed(&f, "recipient@example.org").await;
        let mut conn = f.data.db_conn().unwrap();
        conn.batch_execute(
            "INSERT INTO memberships(user_id,role_id,host_id,active) VALUES(8,1,1,0)",
        )
        .unwrap();
        drop(conn);
        assert!(
            respond(
                f.data.clone(),
                host(1),
                web::Path::from(id.clone()),
                auth(8),
                web::Json(Respond {
                    action: "accept".into(),
                    title: None,
                    relationship: None
                })
            )
            .await
            .is_err()
        );
        respond(
            f.data.clone(),
            host(1),
            web::Path::from(id.clone()),
            auth(8),
            web::Json(Respond {
                action: "decline".into(),
                title: None,
                relationship: None,
            }),
        )
        .await
        .unwrap();
        let mut conn = f.data.db_conn().unwrap();
        assert_eq!(lookup(&mut conn, &id, 1).unwrap().status, "declined");
        let count = diesel::sql_query("SELECT COUNT(*) AS count FROM drafts WHERE submitted_by=8")
            .get_result::<Count>(&mut conn)
            .unwrap()
            .count;
        assert_eq!(count, 0);
    }
    #[actix_web::test]
    async fn summary_counts_all_members_without_exposing_records_or_other_hosts() {
        let f = fixture();
        send_failed(&f, "recipient@example.org").await;
        let mut conn = f.data.db_conn().unwrap();
        let payload:NewDraft=serde_json::from_value(json!({"doc_type":"experiment","title":"DO NOT REVEAL THIS TITLE","body_md":"SECRET BODY","host_id":1,"submitted_by":8,"status":"draft","meta":{}})).unwrap();
        crate::services::draft_service::DraftService::create_draft(&mut conn, &payload).unwrap();
        let entity = LedgerService::get_user_entity_id(&mut conn, 1, 9).unwrap();
        diesel::sql_query(
            "UPDATE entities SET entity_type='SECRET CUSTOM TYPE',name='SECRET NAME' WHERE id=?",
        )
        .bind::<Text, _>(&entity)
        .execute(&mut conn)
        .unwrap();
        let event = crate::schema::flow_events::table
            .first::<crate::models::flow_events::FlowEvent>(&mut conn)
            .unwrap();
        let mut event = serde_json::to_value(event).unwrap();
        event["id"] = json!(Uuid::new_v4().to_string());
        event["resource_type"] = json!("SECRET RESOURCE");
        let event: crate::models::flow_events::NewFlowEvent =
            serde_json::from_value(event).unwrap();
        diesel::insert_into(crate::schema::flow_events::table)
            .values(event)
            .execute(&mut conn)
            .unwrap();
        diesel::sql_query("INSERT INTO entity_relationships(id,from_entity,to_entity,host_id,relationship_type) SELECT ?,from_entity,to_entity,host_id,'SECRET RELATION' FROM entity_relationships LIMIT 1").bind::<Text,_>(Uuid::new_v4().to_string()).execute(&mut conn).unwrap();
        let summary = crate::routes::member_ledger_summary::summary(&mut conn, 1).unwrap();
        assert_eq!(
            summary
                .nodes
                .iter()
                .find(|n| n.id == "document:experiment")
                .unwrap()
                .count,
            2
        );
        assert_eq!(summary.event_count, 4);
        assert!(summary.relationship_count > 0);
        let result = serde_json::to_string(&summary).unwrap();
        for secret in [
            "SECRET",
            "DO NOT REVEAL",
            "recipient@example.org",
            "sender@example.org",
            &f.document.to_string(),
        ] {
            assert!(!result.contains(secret));
        }
        let other = crate::routes::member_ledger_summary::summary(&mut conn, 2).unwrap();
        assert_eq!(other.entity_count, 0);
        assert_eq!(other.event_count, 0);
        assert_eq!(other.relationship_count, 0);
    }
    #[actix_web::test]
    async fn password_reset_is_host_bound_expiring_single_use_and_preserves_disabled_accounts() {
        let f = fixture();
        let mut conn = f.data.db_conn().unwrap();
        let token = Uuid::new_v4().to_string();
        diesel::sql_query("INSERT INTO member_password_resets(token_hash,user_id,host_id,expires_at) VALUES (?,8,1,datetime('now','+30 minutes'))").bind::<Text,_>(hash(&token)).execute(&mut conn).unwrap();
        use crate::routes::member_password_reset::complete_password;
        assert!(complete_password(&mut conn, 2, &token, "new-long-password").is_err());
        assert!(complete_password(&mut conn, 1, "bad", "new-long-password").is_err());
        assert!(complete_password(&mut conn, 1, &token, "short").is_err());
        conn.batch_execute(
            "UPDATE member_password_resets SET expires_at=datetime('now','-1 minute')",
        )
        .unwrap();
        assert!(complete_password(&mut conn, 1, &token, "new-long-password").is_err());
        conn.batch_execute(
            "UPDATE member_password_resets SET expires_at=datetime('now','+1 minute')",
        )
        .unwrap();
        complete_password(&mut conn, 1, &token, "new-long-password").unwrap();
        assert!(complete_password(&mut conn, 1, &token, "another-long-password").is_err());
        let user = users::get_user(&mut conn, 8).unwrap();
        assert!(bcrypt::verify("new-long-password", &user.password_hash).unwrap());
        let token = Uuid::new_v4().to_string();
        diesel::sql_query("INSERT INTO member_password_resets(token_hash,user_id,host_id,expires_at) VALUES (?,8,1,datetime('now','+30 minutes'))").bind::<Text,_>(hash(&token)).execute(&mut conn).unwrap();
        conn.batch_execute("UPDATE users SET is_active=0 WHERE id=8")
            .unwrap();
        assert!(complete_password(&mut conn, 1, &token, "another-long-password").is_err());
    }
    #[actix_web::test]
    async fn recovery_requests_do_not_disclose_whether_an_account_exists() {
        let f = fixture();
        send_failed(&f, "recipient@example.org").await;
        use crate::routes::member_password_reset::{RequestReset, request};
        let req = || actix_web::test::TestRequest::default().to_http_request();
        let missing = body(
            request(
                f.data.clone(),
                host(1),
                req(),
                web::Json(RequestReset {
                    email: "missing@example.org".into(),
                }),
            )
            .await
            .unwrap(),
        )
        .await;
        f.data.rate_limiter.lock().unwrap().clear();
        let existing = body(
            request(
                f.data.clone(),
                host(1),
                req(),
                web::Json(RequestReset {
                    email: "recipient@example.org".into(),
                }),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(existing, missing);
    }
    #[actix_web::test]
    async fn original_document_reference_links_to_public_invitation_without_private_access() {
        let f = fixture();
        let id = send_failed(&f, "recipient@example.org").await;
        respond(
            f.data.clone(),
            host(1),
            web::Path::from(id.clone()),
            auth(8),
            web::Json(Respond {
                action: "accept".into(),
                title: None,
                relationship: Some("from".into()),
            }),
        )
        .await
        .unwrap();
        let mut conn = f.data.db_conn().unwrap();
        let mut graph = crate::models::draft_graph::owner_graph(&mut conn, 8, 1).unwrap();
        assert!(!graph.nodes.iter().any(|n| n.id == f.experiment.to_string()));
        attach_original_links(&mut conn, 8, 1, &mut graph.references).unwrap();
        assert_eq!(graph.references[0]["target"]["invitation_id"], id);
        assert!(
            owned(
                &mut conn,
                &f.experiment.to_string(),
                8,
                1,
                DocType::Experiment
            )
            .is_err()
        );
    }
    #[actix_web::test]
    async fn invitation_save_and_viewer_publish_work_through_authenticated_http_routes() {
        use crate::routes::{experiment_invitations,experiment_viewer};
        use actix_session::{Session,SessionMiddleware,storage::CookieSessionStore};
        use actix_web::{App,HttpMessage,dev::Service,cookie::Key,test};
        let f=fixture();
        crate::models::memberships::ensure_initial_membership(&mut f.data.db_conn().unwrap(),7,1).unwrap();
        let app=test::init_service(App::new().app_data(f.data.clone())
            .wrap(SessionMiddleware::new(CookieSessionStore::default(),Key::generate()))
            .wrap_fn(|req,srv|{req.extensions_mut().insert(host(1));srv.call(req)})
            .route("/test-session",web::post().to(|session:Session|async move{session.insert("user_id",7).unwrap();HttpResponse::Ok().finish()}))
            .service(web::scope("/api/experiment-invitations").service(experiment_invitations::scope(&RoutePath::new(&["/api","experiment-invitations"]))))
            .service(web::scope("/api/experiments").service(experiment_viewer::scope(&RoutePath::new(&["/api","experiments"]))))).await;
        let login=test::call_service(&app,test::TestRequest::post().uri("/test-session").to_request()).await;
        let cookie=login.response().cookies().next().unwrap().into_owned();
        let document="e215fb37-67de-438a-ae3f-7d006d25e1ee";
        let path=format!("/api/experiment-invitations/experiment/{}",f.experiment);
        let mut payload=json!({"document_id":document,"expected_revision":null,"purpose":"feedback","title":"Feedback on Skagit Commons - Potluck","body":"How has this experiment affected you? Share feedback, a story, or an outcome you noticed.","description":"How has this experiment affected you? Share feedback, a story, or an outcome you noticed.","image":"/api/shares/default-photo.jpg"});
        let saved=test::call_service(&app,test::TestRequest::post().uri(&path).cookie(cookie.clone()).set_json(&payload).to_request()).await;
        assert_eq!(saved.status(),actix_web::http::StatusCode::OK);
        let saved:serde_json::Value=test::read_body_json(saved).await;
        assert_eq!(saved["document_id"],document);
        let listed=test::call_service(&app,test::TestRequest::get().uri(&path).cookie(cookie.clone()).to_request()).await;
        assert_eq!(listed.status(),actix_web::http::StatusCode::OK);
        let listed:serde_json::Value=test::read_body_json(listed).await;
        assert_eq!(listed["invitations"].as_array().unwrap().len(),1);
        payload["expected_revision"]=listed["invitations"][0]["revision_id"].clone();
        payload["title"]=json!("Updated feedback invitation");
        let updated=test::call_service(&app,test::TestRequest::post().uri(&path).cookie(cookie.clone()).set_json(&payload).to_request()).await;
        assert_eq!(updated.status(),actix_web::http::StatusCode::OK);
        let updated:serde_json::Value=test::read_body_json(updated).await;
        assert_eq!(updated["group_id"],saved["group_id"]);
        let listed=test::call_service(&app,test::TestRequest::get().uri(&path).cookie(cookie.clone()).to_request()).await;
        let listed:serde_json::Value=test::read_body_json(listed).await;
        let visibility=format!("/api/experiments/{}/visibility",f.experiment);
        let published=test::call_service(&app,test::TestRequest::post().uri(&visibility).cookie(cookie.clone()).set_json(json!({"sections":[{"document_id":document,"revision_id":listed["invitations"][0]["revision_id"],"audience":"public","group_ids":[]}]})).to_request()).await;
        assert_eq!(published.status(),actix_web::http::StatusCode::OK);
        let settings=test::call_service(&app,test::TestRequest::get().uri(&visibility).cookie(cookie.clone()).to_request()).await;
        assert_eq!(settings.status(),actix_web::http::StatusCode::OK);
        let settings:serde_json::Value=test::read_body_json(settings).await;
        assert!(settings["sections"].as_array().unwrap().iter().any(|s|s["document_id"]==document&&s["audience"]=="public"));
        let viewed=test::call_service(&app,test::TestRequest::get().uri(&format!("/api/experiments/{}/view",f.experiment)).to_request()).await;
        assert_eq!(viewed.status(),actix_web::http::StatusCode::OK);
        let viewed:serde_json::Value=test::read_body_json(viewed).await;
        assert_eq!(viewed["sections"][0]["title"],"Updated feedback invitation");
        assert!(!viewed.to_string().contains("Private notes"));
        let unauthenticated=test::call_service(&app,test::TestRequest::post().uri(&path).set_json(&payload).to_request()).await;
        assert_eq!(unauthenticated.status(),actix_web::http::StatusCode::UNAUTHORIZED);
    }

    #[actix_web::test]
    async fn role_invitations_keep_memberships_permissions_and_feedback_separate() {
        use crate::routes::{experiment_invitations as definitions,experiment_viewer::{self,Publish,Selection},member_shares};
        use crate::models::role_groups;
        let f=fixture();let root=f.experiment.to_string();
        let mut created=Vec::new();
        for purpose in ["collaboration","follow","feedback","advisor"] {
            let request=||web::Json(definitions::Save{document_id:Uuid::new_v4(),expected_revision:None,purpose:purpose.into(),title:format!("{purpose} invitation"),body:format!("Public {purpose} invitation prose"),description:"A separate invitation with a specific purpose.".into(),image:None});
            assert!(definitions::save(f.data.clone(),host(1),auth(8),web::Path::from(root.clone()),request()).await.is_err());
            let saved=body(definitions::save(f.data.clone(),host(1),auth(7),web::Path::from(root.clone()),request()).await.unwrap()).await;
            created.push(saved);
        }
        let overview=body(definitions::list(f.data.clone(),host(1),auth(7),web::Path::from(root.clone())).await.unwrap()).await;
        assert_eq!(overview["invitations"].as_array().unwrap().len(),4);
        let first_row=overview["invitations"].as_array().unwrap().iter().find(|i|i["document_id"]==created[0]["document_id"]).unwrap();
        let changed=|purpose:&str,revision:Uuid|web::Json(definitions::Save{document_id:Uuid::parse_str(created[0]["document_id"].as_str().unwrap()).unwrap(),expected_revision:Some(revision),purpose:purpose.into(),title:"Changed invitation".into(),body:"Changed public text".into(),description:"A separate invitation with a specific purpose.".into(),image:None});
        assert!(definitions::save(f.data.clone(),host(1),auth(7),web::Path::from(root.clone()),changed("follow",Uuid::parse_str(first_row["revision_id"].as_str().unwrap()).unwrap())).await.is_err());
        assert!(definitions::save(f.data.clone(),host(1),auth(7),web::Path::from(root.clone()),changed("collaboration",Uuid::new_v4())).await.is_err());
        let collab=created[0]["share_id"].as_str().unwrap().to_owned();
        let follow=created[1]["share_id"].as_str().unwrap().to_owned();
        let feedback=created[2]["share_id"].as_str().unwrap().to_owned();
        assert!(definitions::view(f.data.clone(),host(2),web::Path::from(collab.clone()),None).await.is_err());
        {use actix_web::{App,HttpMessage,dev::Service};
         let app=actix_web::test::init_service(App::new().app_data(f.data.clone()).wrap_fn(|req,srv|{req.extensions_mut().insert(host(1));srv.call(req)})
          .service(web::scope("/api/shares").service(member_shares::scope(&RoutePath::new(&["/api","shares"]))))
          .service(web::scope("/api/experiment-invitations").service(definitions::scope(&RoutePath::new(&["/api","experiment-invitations"]))))).await;
         let response=actix_web::test::call_service(&app,actix_web::test::TestRequest::get().uri(&format!("/api/shares/{feedback}/preview")).to_request()).await;
         assert!(response.status().is_success());let html=String::from_utf8(actix_web::test::read_body(response).await.to_vec()).unwrap();assert!(html.contains(&format!("/invitations/?share={feedback}")));
         let response=actix_web::test::call_service(&app,actix_web::test::TestRequest::get().uri(&format!("/api/experiment-invitations/{feedback}")).to_request()).await;
         assert!(response.status().is_success());let public:serde_json::Value=actix_web::test::read_body_json(response).await;assert_eq!(public["purpose"],"feedback");assert!(public.get("members").is_none());
        }
        let collaboration_list=|user| experiment_viewer::collaborations(f.data.clone(),host(1),auth(user));
        assert_eq!(body(collaboration_list(9).await.unwrap()).await,json!([]));
        assert!(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),Some(auth(9))).await.is_err());
        for _ in 0..2 {definitions::accept(f.data.clone(),host(1),auth(8),web::Path::from(follow.clone())).await.unwrap();}
        definitions::accept(f.data.clone(),host(1),auth(9),web::Path::from(collab.clone())).await.unwrap();
        assert_eq!(body(collaboration_list(9).await.unwrap()).await,json!([{"document_id":root,"title":"Seed experiment"}]));
        assert_eq!(body(collaboration_list(8).await.unwrap()).await,json!([]));
        let before_publication=body(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),Some(auth(9))).await.unwrap()).await;
        assert_eq!(before_publication["collaboration"]["title"],"Seed experiment");
        assert_eq!(before_publication["sections"],json!([]));
        assert!(!before_publication.to_string().contains("Private notes"));

        assert!(definitions::accept(f.data.clone(),host(1),auth(8),web::Path::from(feedback.clone())).await.is_err());
        let collab_group=created[0]["group_id"].as_str().unwrap().to_owned();
        let follow_group=created[1]["group_id"].as_str().unwrap().to_owned();
        {let mut c=f.data.db_conn().unwrap();assert_eq!(role_groups::memberships(&mut c,&root,1,8).unwrap(),vec![follow_group.clone()]);
            assert_eq!(role_groups::memberships(&mut c,&root,1,9).unwrap(),vec![collab_group.clone()]);
            let n=diesel::sql_query("SELECT COUNT(*) AS count FROM flow_events WHERE to_entity=? AND resource_type='group_member_joined'").bind::<Text,_>(&follow_group).get_result::<Count>(&mut c).unwrap().count;assert_eq!(n,1);
            assert!(crate::models::entities::get_entity(&mut c,&collab_group).is_err());
        }
        let revision={let mut c=f.data.db_conn().unwrap();let head=draft_revisions::document_head(&mut c,&root).unwrap();draft_revisions::metadata(&mut c,head).unwrap().revision_id};
        let selection=||web::Json(Publish{sections:vec![Selection{document_id:f.experiment,revision_id:Uuid::parse_str(&revision).unwrap(),audience:"group".into(),group_ids:vec![Uuid::parse_str(&collab_group).unwrap()]}]});
        experiment_viewer::publish(f.data.clone(),host(1),auth(7),web::Path::from(root.clone()),selection()).await.unwrap();
        assert!(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),None).await.is_err());
        assert!(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),Some(auth(8))).await.is_err());
        let accepted=body(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),Some(auth(9))).await.unwrap()).await;
        assert_eq!(accepted["sections"].as_array().unwrap().len(),1);assert!(accepted["sections"][0].get("details").is_none());assert!(accepted["sections"][0].get("group_ids").is_none());
        {let mut c=f.data.db_conn().unwrap();assert!(owned(&mut c,&root,9,1,DocType::Experiment).is_err());diesel::sql_query("UPDATE memberships SET active=0 WHERE user_id=9 AND host_id=1").execute(&mut c).unwrap();}
        assert!(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),Some(auth(9))).await.is_err());
        {let mut c=f.data.db_conn().unwrap();diesel::sql_query("UPDATE memberships SET active=1 WHERE user_id=9 AND host_id=1").execute(&mut c).unwrap();}
        let actor={let mut c=f.data.db_conn().unwrap();LedgerService::get_user_entity_id(&mut c,1,9).unwrap()};
        assert!(definitions::remove(f.data.clone(),host(1),auth(8),web::Path::from((root.clone(),collab_group.clone(),actor.clone()))).await.is_err());
        definitions::remove(f.data.clone(),host(1),auth(7),web::Path::from((root.clone(),collab_group.clone(),actor))).await.unwrap();
        assert_eq!(body(collaboration_list(9).await.unwrap()).await,json!([]));
        assert!(experiment_viewer::view(f.data.clone(),host(1),web::Path::from(root.clone()),Some(auth(9))).await.is_err());
        assert!(definitions::accept(f.data.clone(),host(1),auth(9),web::Path::from(collab.clone())).await.is_err());
        let response_id=Uuid::new_v4();let response=||web::Json(member_shares::Respond{id:response_id,kind:"outcome".into(),body:"We started composting every week.".into(),name:String::new()});
        for _ in 0..2 {member_shares::respond(f.data.clone(),host(1),web::Path::from(feedback.clone()),actix_web::test::TestRequest::default().to_http_request(),response()).await.unwrap();}
        let overview=body(definitions::list(f.data.clone(),host(1),auth(7),web::Path::from(root.clone())).await.unwrap()).await;
        let feedback_row=overview["invitations"].as_array().unwrap().iter().find(|i|i["purpose"]=="feedback").unwrap();
        assert_eq!(feedback_row["responses"].as_array().unwrap().len(),1);assert!(feedback_row["members"].as_array().unwrap().is_empty());
        let public=body(definitions::view(f.data.clone(),host(1),web::Path::from(feedback.clone()),None).await.unwrap()).await;
        assert!(!public.to_string().contains("composting"));assert!(public.get("members").is_none());
        let direct_share = body(member_shares::create(f.data.clone(), host(1), auth(7), web::Json(member_shares::Create {
            document_id: f.experiment, title: "Seed experiment".into(),
            description: "A public experiment in the garden.".into(),
            image: None, body: "Public story".into(),
        })).await.unwrap()).await;
        for share in [feedback.as_str(), direct_share["id"].as_str().unwrap()] {
            f.data.rate_limiter.lock().unwrap().clear();
            let response = member_shares::respond(
                f.data.clone(), host(1), web::Path::from(share.to_owned()),
                actix_web::test::TestRequest::default().to_http_request(),
                web::Json(member_shares::Respond {
                    id: Uuid::new_v4(), kind: "feedback".into(),
                    body: "Private feedback text".into(), name: "Visitor".into(),
                }),
            ).await.unwrap();
            assert_eq!(response.status(), actix_web::http::StatusCode::CREATED);
        }
        let graph = body(crate::routes::drafts_api::get_graph_api(f.data.clone(), auth(7), host(1)).await.unwrap()).await;
        assert_eq!(graph["feedback_counts"][&root], 2);
        assert!(!graph.to_string().contains("Private feedback text"));
        let other_graph = body(crate::routes::drafts_api::get_graph_api(f.data.clone(), auth(8), host(1)).await.unwrap()).await;
        assert_eq!(other_graph["feedback_counts"], json!({}));
        let mut conn = f.data.db_conn().unwrap();
        assert!(member_shares::experiment_feedback_counts(&mut conn, 2, 7).unwrap().is_empty());
        drop(conn);
        let feedback_group = feedback_row["group_id"].as_str().unwrap().to_owned();
        definitions::close(f.data.clone(), host(1), auth(7), web::Path::from((root.clone(), feedback_group))).await.unwrap();
        let overview = body(definitions::list(f.data.clone(), host(1), auth(7), web::Path::from(root.clone())).await.unwrap()).await;
        let closed = overview["invitations"].as_array().unwrap().iter().find(|row| row["purpose"] == "feedback").unwrap();
        assert_eq!(closed["active"], false);
        assert_eq!(closed["responses"].as_array().unwrap().len(), 2);
        assert!(closed["url"].is_null());
        let wrong_group=web::Json(Publish{sections:vec![Selection{document_id:f.experiment,revision_id:Uuid::parse_str(&revision).unwrap(),audience:"group".into(),group_ids:vec![Uuid::new_v4()]}]});
        assert!(experiment_viewer::publish(f.data.clone(),host(1),auth(7),web::Path::from(root.clone()),wrong_group).await.is_err());
        definitions::accept(f.data.clone(),host(1),auth(8),web::Path::from(created[3]["share_id"].as_str().unwrap().to_owned())).await.unwrap();
        {let mut c=f.data.db_conn().unwrap();assert_eq!(role_groups::memberships(&mut c,&root,1,8).unwrap().len(),2);}
        definitions::close(f.data.clone(),host(1),auth(7),web::Path::from((root.clone(),follow_group.clone()))).await.unwrap();
        assert!(definitions::accept(f.data.clone(),host(1),auth(9),web::Path::from(follow)).await.is_err());
        {let mut c=f.data.db_conn().unwrap();assert!(role_groups::memberships(&mut c,&root,1,8).unwrap().contains(&follow_group));}
        let mut c=f.data.db_conn().unwrap();let role=role_groups::invitation_group(&mut c,created[0]["document_id"].as_str().unwrap(),1).unwrap().unwrap();
        assert!(role_groups::ensure(&mut c,&root,&role.invitation_id,1,7,"follow").is_err());
        let events=diesel::sql_query("SELECT COUNT(*) AS count FROM flow_events WHERE to_entity=? AND resource_type='group_member_removed'").bind::<Text,_>(&collab_group).get_result::<Count>(&mut c).unwrap().count;assert_eq!(events,1);
    }

    #[actix_web::test]
    async fn public_experiment_responses_are_private_scoped_and_retry_safe() {
        use crate::routes::member_shares::{self, Create, Respond};
        let f=fixture();
        let created=body(member_shares::create(f.data.clone(),host(1),auth(7),web::Json(Create {
            document_id:f.experiment,title:"Garden".into(),description:"A public experiment in the garden.".into(),image:None,body:"Public story".into(),
        })).await.unwrap()).await;
        let id=created["id"].as_str().unwrap().to_owned();
        let response_id=Uuid::new_v4();
        let input=|kind:&str|web::Json(Respond{id:response_id,kind:kind.into(),body:"Our household now composts every week.".into(),name:"A neighbor".into()});
        let req=||actix_web::test::TestRequest::default().to_http_request();
        assert!(member_shares::respond(f.data.clone(),host(2),web::Path::from(id.clone()),req(),input("outcome")).await.is_err());
        assert!(member_shares::respond(f.data.clone(),host(1),web::Path::from(id.clone()),req(),input("invalid")).await.is_err());
        assert_eq!(member_shares::respond(f.data.clone(),host(1),web::Path::from(id.clone()),req(),input("outcome")).await.unwrap().status(),actix_web::http::StatusCode::CREATED);
        assert!(member_shares::respond(f.data.clone(),host(1),web::Path::from(id.clone()),req(),input("outcome")).await.unwrap().status().is_success());
        assert!(member_shares::respond(f.data.clone(),host(1),web::Path::from(id.clone()),req(),input("story")).await.is_err());
        let owner=body(member_shares::current(f.data.clone(),host(1),auth(7),web::Path::from(f.experiment.to_string())).await.unwrap()).await;
        assert_eq!(owner["responses"].as_array().unwrap().len(),1);
        assert_eq!(owner["responses"][0]["kind"],"outcome");
        assert_eq!(owner["responses"][0]["name"],"A neighbor");
        assert!(member_shares::current(f.data.clone(),host(1),auth(8),web::Path::from(f.experiment.to_string())).await.is_err());
        let public=body(member_shares::view(f.data.clone(),host(1),web::Path::from(id.clone()),None).await.unwrap()).await;
        assert!(!public.to_string().contains("household"));
        assert!(public.get("responses").is_none());
        let limited=member_shares::respond(f.data.clone(),host(1),web::Path::from(id.clone()),req(),web::Json(Respond{id:Uuid::new_v4(),kind:"feedback".into(),body:"More feedback".into(),name:String::new()})).await.unwrap();
        assert_eq!(limited.status(),actix_web::http::StatusCode::TOO_MANY_REQUESTS);
        member_shares::revoke(f.data.clone(),host(1),auth(7),web::Path::from(id.clone())).await.unwrap();
        assert!(member_shares::respond(f.data.clone(),host(1),web::Path::from(id),req(),input("outcome")).await.is_err());
    }
    #[actix_web::test]
    async fn shared_urls_serve_crawler_metadata_without_javascript_or_private_fields() {
        use crate::routes::member_shares::{self, Create};
        use actix_web::{App, HttpMessage, dev::Service};
        let f = fixture();
        let request = || {
            web::Json(Create {
                document_id: f.experiment,
                title: "Public garden & learning".into(),
                description: "Explore a small garden experiment and share what we learn together."
                    .into(),
                image: Some("/uploads/garden.jpg".into()),
                body: "## Public story\n\nOnly the words I chose to share.".into(),
            })
        };
        assert!(
            member_shares::create(f.data.clone(), host(1), auth(8), request())
                .await
                .is_err()
        );
        let created = body(
            member_shares::create(f.data.clone(), host(1), auth(7), request())
                .await
                .unwrap(),
        )
        .await;
        let id = created["id"].as_str().unwrap().to_owned();
        let duplicate = body(
            member_shares::create(f.data.clone(), host(1), auth(7), request())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(duplicate["id"], id);
        let public = body(
            member_shares::view(f.data.clone(), host(1), web::Path::from(id.clone()), None)
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            public["body"],
            "## Public story\n\nOnly the words I chose to share."
        );
        for secret in [
            "Private notes",
            "password",
            "recipient@example.org",
            "document_id",
            "owner_id",
        ] {
            assert!(!public.to_string().contains(secret));
        }
        assert!(
            member_shares::view(f.data.clone(), host(2), web::Path::from(id.clone()), None)
                .await
                .is_err()
        );
        let app = actix_web::test::init_service(
            App::new()
                .app_data(f.data.clone())
                .wrap_fn(|req, srv| {
                    req.extensions_mut().insert(host(1));
                    srv.call(req)
                })
                .service(
                    web::scope("/api/shares")
                        .service(member_shares::scope(&RoutePath::new(&["/api", "shares"]))),
                ),
        )
        .await;
        let response = actix_web::test::call_service(
            &app,
            actix_web::test::TestRequest::get()
                .uri(&format!("/api/shares/{id}/preview"))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
        assert!(
            response
                .headers()
                .get("Content-Type")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        let html = String::from_utf8(
            actix_web::body::to_bytes(response.into_body())
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("property=\"og:title\" content=\"Public garden &amp; learning\""));
        assert!(
            html.contains(
                "property=\"og:image\" content=\"https://example.org/uploads/garden.jpg\""
            )
        );
        assert!(html.contains("name=\"twitter:card\" content=\"summary_large_image\""));
        assert!(html.contains(&format!("https://example.org/api/shares/{id}/preview")));
        assert!(!html.contains("Private notes"));
        assert!(!html.contains("setup_hash"));
        let response = actix_web::test::call_service(
            &app,
            actix_web::test::TestRequest::get()
                .uri("/api/shares/default-photo.jpg")
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
        assert_eq!(
            response.headers().get("Content-Type").unwrap(),
            "image/jpeg"
        );
        member_shares::follow(
            f.data.clone(),
            host(1),
            auth(8),
            web::Path::from(id.clone()),
        )
        .await
        .unwrap();
        member_shares::follow(
            f.data.clone(),
            host(1),
            auth(8),
            web::Path::from(id.clone()),
        )
        .await
        .unwrap();
        let current = body(
            member_shares::current(
                f.data.clone(),
                host(1),
                auth(7),
                web::Path::from(f.experiment.to_string()),
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(current["followers"].as_array().unwrap().len(), 1);
        assert!(
            member_shares::current(
                f.data.clone(),
                host(1),
                auth(8),
                web::Path::from(f.experiment.to_string())
            )
            .await
            .is_err()
        );
        assert!(
            member_shares::revoke(
                f.data.clone(),
                host(1),
                auth(8),
                web::Path::from(id.clone())
            )
            .await
            .is_err()
        );
        member_shares::revoke(
            f.data.clone(),
            host(1),
            auth(7),
            web::Path::from(id.clone()),
        )
        .await
        .unwrap();
        assert!(
            member_shares::view(f.data.clone(), host(1), web::Path::from(id.clone()), None)
                .await
                .is_err()
        );
    }
    #[actix_web::test]
    async fn invitation_previews_have_individual_metadata_and_no_account_credentials() {
        let f = fixture();
        let id = send_failed(&f, "new.person@example.org").await;
        let response = share_preview(f.data.clone(), host(1), web::Path::from(id.clone()))
            .await
            .unwrap();
        let html = String::from_utf8(
            actix_web::body::to_bytes(response.into_body())
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(html.contains("property=\"og:title\" content=\"Seed experiment\""));
        assert!(html.contains("property=\"og:description\" content=\"Public invitation text\""));
        assert!(html.contains("https://example.org/api/shares/default-photo.jpg"));
        assert!(html.contains(&format!("https://example.org/api/invitations/{id}/share")));
        assert!(!html.contains("new.person@example.org"));
        assert!(!html.contains("Private notes"));
        assert!(!html.contains("setup_hash"));
        assert!(
            share_preview(f.data.clone(), host(2), web::Path::from(id))
                .await
                .is_err()
        );
        let escaped = crate::routes::member_shares::preview_html(
            "</title><script>alert(1)</script>",
            "A \"description\" & details",
            "https://example.org/a.jpg",
            "https://example.org/share",
            "/shares/?id=test",
        );
        assert!(!escaped.contains("<script>alert(1)"));
        assert!(escaped.contains("&lt;script&gt;"));
        assert!(
            crate::routes::member_shares::photo("https://example.org", Some("javascript:alert(1)"))
                .is_err()
        );
    }
}
