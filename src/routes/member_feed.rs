use super::{RoutePath, register};
use crate::{
    app_state::AppState,
    errors::app_error::AppError,
    middleware::host::HostContext,
    models::role_groups,
    types::{MemberRole, method::Method},
    validator::{AuthContext, require_role_for_host},
};
use actix_web::{HttpResponse, web};
use diesel::{
    prelude::*,
    sql_types::{Double, Integer, Nullable, Text},
};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(super) struct Location {
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(QueryableByName, Serialize)]
struct Item {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Text)]
    title: String,
    #[diesel(sql_type = Text)]
    occurred_at: String,
    #[diesel(sql_type = Nullable<Text>)]
    experiment_id: Option<String>,
}

#[derive(QueryableByName)]
struct Story {
    #[diesel(embed)]
    item: Item,
    #[diesel(sql_type = Text)]
    audience: String,
    #[diesel(sql_type = Text)]
    group_ids: String,
    #[diesel(sql_type = Integer)]
    owner_id: i32,
    #[diesel(sql_type = Nullable<Text>)]
    metadata: Option<String>,
}

fn valid_coordinates(latitude: f64, longitude: f64) -> bool {
    latitude.abs() <= 90.0 && longitude.abs() <= 180.0
}

fn nearby(origin: (f64, f64), metadata: Option<&str>) -> bool {
    let coordinates = metadata
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        .and_then(|value| {
            Some((
                value["feed_location"]["latitude"].as_f64()?,
                value["feed_location"]["longitude"].as_f64()?,
            ))
        });
    let Some((latitude, longitude)) = coordinates else {
        return false;
    };
    if !valid_coordinates(latitude, longitude) {
        return false;
    }
    let a = ((latitude - origin.0).to_radians() / 2.0).sin().powi(2)
        + origin.0.to_radians().cos()
            * latitude.to_radians().cos()
            * ((longitude - origin.1).to_radians() / 2.0).sin().powi(2);
    12_742.0 * a.clamp(0.0, 1.0).sqrt().asin() <= 50.0
}

fn items(
    conn: &mut SqliteConnection,
    host: i32,
    user: i32,
    location: Option<(f64, f64)>,
) -> Result<Vec<Item>, AppError> {
    let mut items = diesel::sql_query(
        "SELECT f.id, 'invitation_accepted' AS kind, i.title,
                strftime('%Y-%m-%dT%H:%M:%fZ', f.timestamp) AS occurred_at,
                NULL AS experiment_id
         FROM member_invitations i
         JOIN flow_events f ON f.host_id=i.host_id AND f.to_entity=i.invitation_document
            AND json_extract(CASE WHEN json_valid(f.details) THEN f.details END, '$.invitation_id')=i.id
         WHERE i.host_id=? AND (i.sender_id=? OR i.recipient_id=?)
            AND i.status='accepted' AND f.resource_type='invitation_accepted'
         ORDER BY occurred_at DESC, f.id LIMIT 50",
    )
    .bind::<Integer,_>(host)
    .bind::<Integer,_>(user)
    .bind::<Integer,_>(user)
    .load::<Item>(conn)?;

    let stories = diesel::sql_query(
        "SELECT s.document_id AS id, 'story' AS kind, s.title, s.experiment_id,
                strftime('%Y-%m-%dT%H:%M:%fZ', r.saved_at) AS occurred_at,
                s.audience, s.group_ids, project.submitted_by AS owner_id, snapshot.meta AS metadata
         FROM experiment_view_sections s
         JOIN draft_documents p ON p.document_id=s.experiment_id
         JOIN drafts project ON project.id=p.current_draft_id
         JOIN draft_documents d ON d.document_id=s.document_id
         JOIN drafts head ON head.id=d.current_draft_id AND head.host_id=project.host_id
         JOIN draft_revision_records r ON r.revision_id=s.revision_id AND r.document_id=d.document_id
         JOIN drafts snapshot ON snapshot.id=r.draft_id AND snapshot.host_id=project.host_id
         WHERE project.host_id=? AND project.doc_type='experiment' AND project.status!='deleted'
            AND head.status!='deleted' AND s.doc_type='story'
         ORDER BY occurred_at DESC, s.document_id, s.experiment_id",
    )
    .bind::<Integer,_>(host)
    .load::<Story>(conn)?;

    let mut memberships = std::collections::HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for story in stories {
        let experiment = story.item.experiment_id.as_deref().unwrap_or_default();
        if !memberships.contains_key(experiment) {
            memberships.insert(
                experiment.to_owned(),
                role_groups::memberships(conn, experiment, host, user)?,
            );
        }
        let groups = &memberships[experiment];
        let owner = story.owner_id == user;
        let visible = super::experiment_viewer::section_visible(
            &story.audience,
            &story.group_ids,
            owner,
            groups,
        );
        if visible
            && (owner
                || !groups.is_empty()
                || (story.audience == "public"
                    && location.is_some_and(|origin| nearby(origin, story.metadata.as_deref()))))
            && seen.insert(story.item.id.clone())
        {
            items.push(story.item);
            if seen.len() == 50 {
                break;
            }
        }
    }
    items.sort_by(|a, b| {
        b.occurred_at
            .cmp(&a.occurred_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    items.truncate(50);
    Ok(items)
}

pub(super) async fn get(
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
    location: web::Json<Location>,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(
        &auth,
        host.0.id,
        &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin],
    )?;
    let location = match (location.latitude, location.longitude) {
        (None, None) => None,
        (Some(lat), Some(lon)) if valid_coordinates(lat, lon) => Some((lat, lon)),
        _ => return Err(AppError::BadRequest("Invalid feed location.".into())),
    };
    let mut conn = data.db_conn()?;
    let items = conn.transaction(|conn| items(conn, host.0.id, auth.user_id, location))?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", "private, no-store"))
        .json(items))
}

#[derive(QueryableByName, Serialize)]
struct MapPlace {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    title: String,
    #[diesel(sql_type = Nullable<Text>)]
    viewer_id: Option<String>,
    #[diesel(sql_type = Double)]
    latitude: f64,
    #[diesel(sql_type = Double)]
    longitude: f64,
    #[diesel(sql_type = Nullable<Text>)]
    location_precision: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Bool)]
    is_mine: bool,
    #[diesel(sql_type = Nullable<Text>)]
    story_key: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    story_type: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    event_id: Option<String>,
    #[serde(skip)]
    #[diesel(sql_type = Nullable<Text>)]
    public_story: Option<String>,
    #[serde(skip)]
    #[diesel(sql_type = Nullable<Text>)]
    byline: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    image_url: Option<String>,
}

// Story photos are standalone Markdown images, emitted by photoMarkdown.
// Return only local default-size uploads. Never forward arbitrary image links,
// the original file with camera metadata, or the story text in the map feed.
fn map_photo(
    story: &str,
    site: &reqwest::Url,
    prefix: &str,
    aliases: &[crate::dev_sites::DevSite],
) -> Option<String> {
    story.lines().find_map(|line| {
        let (_, destination) = line.trim().strip_prefix("![")?.split_once("](")?;
        let raw = destination.strip_suffix(')')?.trim();
        let raw = raw.strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or(raw);
        let url = site.join(raw).ok()?;
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        // Uploads use the request hostname. HostMiddleware maps development
        // aliases to the canonical database host, which owns the same files.
        let host = url.host_str()?;
        let canonical = site.host_str()?;
        if host != canonical && !crate::dev_sites::find_site(aliases, host)
            .is_some_and(|alias| alias.api_host.eq_ignore_ascii_case(canonical))
        {
            return None;
        }
        let filename = url.path().rsplit('/').next()?;
        let (id, ext) = filename.rsplit_once('.')?;
        uuid::Uuid::parse_str(id).ok()?;
        if !matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif") {
            return None;
        }
        let local = super::uploads::upload_image_url(site.clone(), prefix, filename).ok()?;
        let local = reqwest::Url::parse(&local).ok()?;
        (url.path() == local.path()).then(|| local.path().to_owned())
    })
}

#[derive(Deserialize)]
pub(super) struct MapQuery {
    story: Option<String>,
}

pub(super) async fn experiment_map(
    query: web::Query<MapQuery>,
    data: web::Data<AppState>,
    auth: AuthContext,
    host: HostContext,
) -> Result<HttpResponse, AppError> {
    require_role_for_host(&auth, host.0.id, &[MemberRole::Member, MemberRole::Reviewer, MemberRole::Admin])?;
    let mut conn = data.db_conn()?;
    // Use reviewed map coordinates or explicit public feed locations.
    // Never return the original workspace location or private location request.
    let mut places = diesel::sql_query(
        "WITH public_places AS (
            SELECT s.document_id AS id, s.title, s.experiment_id AS viewer_id,
                snapshot.submitted_by AS owner_id, NULL AS story_key, NULL AS event_id, s.body AS public_story, NULL AS byline,
                json_extract(snapshot.meta, '$.feed_location.latitude') AS latitude,
                json_extract(snapshot.meta, '$.feed_location.longitude') AS longitude, NULL AS location_precision
            FROM experiment_view_sections s
            JOIN draft_documents p ON p.document_id=s.experiment_id
            JOIN drafts project ON project.id=p.current_draft_id
            JOIN draft_documents d ON d.document_id=s.document_id
            JOIN drafts head ON head.id=d.current_draft_id AND head.host_id=project.host_id
            JOIN draft_revision_records r ON r.revision_id=s.revision_id AND r.document_id=d.document_id
            JOIN drafts snapshot ON snapshot.id=r.draft_id AND snapshot.host_id=project.host_id
            WHERE project.host_id=? AND project.doc_type='experiment'
                AND project.status!='deleted' AND head.status!='deleted'
                AND s.doc_type='story' AND s.audience='public'
            UNION ALL
            SELECT d.document_id, snapshot.title, NULL, snapshot.submitted_by,
                json_extract(snapshot.meta, '$.experiment_id'), json_extract(snapshot.meta, '$.event_id'),
                COALESCE(json_extract(snapshot.meta, '$.story_markdown'), snapshot.body_md), snapshot.author,
                json_extract(snapshot.meta, '$.latitude'), json_extract(snapshot.meta, '$.longitude'),
                json_extract(snapshot.meta, '$.location_precision')
            FROM draft_documents d
            JOIN drafts head ON head.id=d.current_draft_id
            LEFT JOIN draft_revision_records r ON r.revision_id=d.published_revision_id AND r.document_id=d.document_id
            JOIN drafts snapshot ON snapshot.id=CASE WHEN head.status='approved' THEN head.id ELSE r.draft_id END
                AND snapshot.host_id=head.host_id
            WHERE head.host_id=? AND head.status!='deleted'
                AND snapshot.doc_type='experiment' AND json_extract(snapshot.meta, '$.journey_version')=1
        )
        SELECT id, title, viewer_id, event_id, public_story, byline, NULL AS image_url, CAST(latitude AS REAL) AS latitude, CAST(longitude AS REAL) AS longitude, location_precision,
            CASE
                WHEN story_key GLOB 'raft-story-enter-*-storming-the-sound' THEN 'spot'
                WHEN story_key GLOB 'raft-story-enter-*-storming-the-sound-attention' THEN 'attention'
                WHEN story_key GLOB 'raft-story-enter-*-storming-the-sound-experience' THEN 'experience'
            END AS story_type,
            owner_id=? AS is_mine, CASE WHEN owner_id=? THEN story_key END AS story_key
        FROM public_places
        WHERE typeof(latitude) IN ('integer','real') AND latitude BETWEEN -90 AND 90
            AND typeof(longitude) IN ('integer','real') AND longitude BETWEEN -180 AND 180
            AND (?5 IS NULL OR id=?5)
        ORDER BY title, id",
    )
    .bind::<Integer, _>(host.0.id)
    .bind::<Integer, _>(host.0.id)
    .bind::<Integer, _>(auth.user_id)
    .bind::<Integer, _>(auth.user_id)
    .bind::<Nullable<Text>, _>(query.story.as_deref())
    .load::<MapPlace>(&mut conn)?;
    drop(conn);
    // A reader can only open the same reviewed snapshot eligible for this map.
    if query.story.is_some() {
        let place = places.first().ok_or_else(|| AppError::NotFound("Story unavailable".into()))?;
        let body = place.public_story.as_deref().unwrap_or_default();
        let mut images = Vec::new();
        if let Ok(site) = reqwest::Url::parse(&host.0.base_url) {
            let aliases = data.settings.active_dev_sites();
            for line in body.lines() {
                if let Some(path) = map_photo(line, &site, &data.settings.web_config.image_site_path, &aliases) {
                    if !images.contains(&path) { images.push(path); }
                }
            }
        }
        return Ok(HttpResponse::Ok().insert_header(("Cache-Control", "private, no-store")).json(
            serde_json::json!({"id":place.id,"title":place.title,"author":place.byline,
                "body":body,"images":images})
        ));
    }
    if let Ok(site) = reqwest::Url::parse(&host.0.base_url) {
        let aliases = data.settings.active_dev_sites();
        for place in &mut places {
            place.image_url = place.public_story.take().and_then(|story|
                map_photo(&story, &site, &data.settings.web_config.image_site_path, &aliases));
        }
    }
    Ok(HttpResponse::Ok().insert_header(("Cache-Control", "private, no-store")).json(places))
}

pub fn configure(cfg: &mut web::ServiceConfig, path: &RoutePath) {
    cfg.service(register(
        "member_feed",
        Method::POST,
        path.as_str(),
        "feed",
        get,
        MemberRole::Member,
    ));
    cfg.service(register(
        "member_experiment_map",
        Method::GET,
        path.as_str(),
        "experiment-map",
        experiment_map,
        MemberRole::Member,
    ));
}

#[cfg(test)]
mod map_tests {
    use super::*;

    #[test]
    fn preview_accepts_only_aliases_of_the_current_site() {
        let site = reqwest::Url::parse("https://my.regenerateskagit.org").unwrap();
        let mut alias = crate::dev_sites::DevSite {
            hostname: "mydev.regenerateskagit.org".into(),
            api_host: "my.regenerateskagit.org".into(),
            root: Default::default(),
        };
        let prefix = "./webroot/assets/images/uploads";
        let path = format!("/assets/images/uploads/{}.jpeg", uuid::Uuid::new_v4());
        for scheme in ["http", "https"] {
            let story = format!("A walk.\n\n![River](<{scheme}://mydev.regenerateskagit.org{path}>)");
            assert_eq!(map_photo(&story, &site, prefix, &[]), None);
            assert_eq!(map_photo(&story, &site, prefix, std::slice::from_ref(&alias)), Some(path.clone()));
        }
        alias.api_host = "another.site".into();
        let story = format!("![River](<https://mydev.regenerateskagit.org{path}>)");
        assert_eq!(map_photo(&story, &site, prefix, &[alias]), None);
    }

    #[test]
    fn preview_uses_first_local_photo_only() {
        let site = reqwest::Url::parse("https://site.test/").unwrap();
        let prefix = "./webroot/images";
        let id = uuid::Uuid::new_v4();
        let path = format!("/images/{id}.jpg");
        let rejected = format!("![external](https://other.test{path})\n![original](/images/{id}_full.jpg)");
        assert_eq!(map_photo(&rejected, &site, prefix, &[]), None);
        let story = format!("{rejected}\n![Beach](<https://site.test{path}>)\n![Second](/images/{id}.png)");
        assert_eq!(map_photo(&story, &site, prefix, &[]), Some(path));
        assert_eq!(map_photo("No photo", &site, prefix, &[]), None);
    }
}
