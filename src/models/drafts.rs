use chrono::NaiveDate;

use crate::{
    routes::drafts_api::{self, DraftQuery},
    schema::drafts,
    types::{DocType, DraftStatus, JsonField},
};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use serde::{Deserialize, Serialize};

#[derive(Queryable, Selectable, Serialize, Deserialize, Debug, Clone)]
#[diesel(table_name = drafts)]

pub struct Draft {
    pub id: i32,
    pub doc_type: DocType,
    pub title: String,
    pub description: Option<String>,
    pub tags: Option<String>,
    pub author: Option<String>,
    pub meta: Option<JsonField>,
    pub body_md: String,
    pub status: String,
    pub submitted_by: i32,
    pub submitted_at: Option<chrono::NaiveDateTime>,
    pub reviewed_by: Option<i32>,
    pub reviewed_at: Option<chrono::NaiveDateTime>,
    pub review_notes: Option<String>,
    pub details: Option<String>,
    pub host_id: i32,
}


impl Draft {
    pub fn get_field_value(&self, key: &str) -> Option<String> {
        match key {
            "title" => Some(self.title.clone()),
            "description" => self.description.clone(),
            "author" => self.author.clone(),
            _ => None,
        }
    }
}


#[derive(AsChangeset, Insertable, Deserialize, Serialize, Clone)]
#[diesel(table_name = drafts)]
pub struct NewDraft {
    pub doc_type: String,
    pub title: String,
    pub description: Option<String>,
    pub tags: Option<String>,
    pub author: Option<String>,
    pub body_md: String,
    
    pub meta: Option<JsonField>,
    pub status: Option<String>,
    pub submitted_by: Option<i32>,
    pub submitted_at: Option<chrono::NaiveDateTime>,
    pub reviewed_by: Option<i32>,
    pub reviewed_at: Option<chrono::NaiveDateTime>,
    pub review_notes: Option<String>,
    pub details: Option<String>,
    #[serde(default)]
    pub host_id: i32,
}


const EXPLICIT_TAGS: &str = "private_explicit_tags";

pub fn normalize_tag(tag: &str) -> String {
    tag.trim().trim_start_matches('#').trim().to_lowercase()
}

fn parse_tags(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_else(|_| raw.split(',').map(str::to_owned).collect())
}

fn explicit_tags(tags: Option<&str>, meta: Option<&JsonField>) -> Vec<String> {
    if let Some(tags) = meta.and_then(|m| m.0.get(EXPLICIT_TAGS)) {
        return serde_json::from_value(tags.clone()).unwrap_or_default();
    }
    let mut values = tags.map(parse_tags).unwrap_or_default();
    if let Some(legacy) = meta.and_then(|m| m.0.get("tags")) {
        values.extend(match legacy.as_str() {
            Some(raw) => parse_tags(raw),
            None => serde_json::from_value(legacy.clone()).unwrap_or_default(),
        });
    }
    values
}

fn unique_tags(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    tags.into_iter().map(|tag| normalize_tag(&tag)).filter(|tag| !tag.is_empty())
        .collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

fn markdown_tags(body: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut fence = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = trimmed.chars().next().filter(|c| matches!(c, '`' | '~')) {
            let length = trimmed.chars().take_while(|&c| c == marker).count();
            if let Some((open, minimum)) = fence {
                if marker == open && length >= minimum && trimmed[length..].trim().is_empty() {
                    fence = None;
                    continue;
                }
            } else if length >= 3 {
                fence = Some((marker, length));
                continue;
            }
        }
        if fence.is_some() || line.starts_with("    ") || line.starts_with('\t') { continue; }

        let mut previous = ' ';
        let mut chars = line.chars().peekable();
        let mut code = None;
        while let Some(c) = chars.next() {
            if c == '`' {
                let mut length = 1;
                while chars.next_if_eq(&'`').is_some() { length += 1; }
                if code == Some(length) { code = None; }
                else if code.is_none() { code = Some(length); }
            }
            if code.is_none() && c == '#' && (previous.is_whitespace() || "([{>.,:;!?".contains(previous)) {
                let mut tag = String::new();
                while let Some(c) = chars.next_if(|c| c.is_alphanumeric() || matches!(c, '-' | '_')) {
                    tag.push(c);
                }
                if tag.starts_with(char::is_alphanumeric) { tags.push(tag.trim_end_matches(['-', '_']).to_owned()); }
            }
            previous = c;
        }
    }
    tags
}

impl Draft {
    pub fn explicit_tags(&self) -> Vec<String> {
        unique_tags(explicit_tags(self.tags.as_deref(), self.meta.as_ref()))
    }

    pub fn tag_names(&self) -> Vec<String> {
        unique_tags(self.explicit_tags().into_iter().chain(markdown_tags(&self.body_md)))
    }
}

impl NewDraft {
    pub fn store_tags(&mut self, tags: Option<Vec<String>>) {
        let tags = unique_tags(tags.unwrap_or_else(|| explicit_tags(self.tags.as_deref(), self.meta.as_ref())));
        self.tags = Some(serde_json::json!(unique_tags(tags.iter().cloned().chain(markdown_tags(&self.body_md)))).to_string());
        // Keep tag provenance so removing a hashtag from the body drops it
        // unless the author also added it explicitly.
        let meta = self.meta.get_or_insert_with(|| JsonField(serde_json::json!({})));
        if let Some(meta) = meta.0.as_object_mut() {
            meta.remove("tags");
            meta.insert(EXPLICIT_TAGS.into(), serde_json::json!(tags));
        }
    }
}

// READ all
pub fn _get_drafts(conn: &mut SqliteConnection) -> QueryResult<Vec<Draft>> {
    //drafts::table.load(conn)
    drafts::table.filter(diesel::dsl::sql::<diesel::sql_types::Bool>("drafts.id IN (SELECT current_draft_id FROM draft_documents)")).filter(drafts::status.ne("deleted")).filter(drafts::doc_type.ne("config")).select(Draft::as_select()).load(conn)
}


pub fn get_drafts_for_user(
    conn: &mut SqliteConnection,
    other_user_id: i32,
    in_host_id: i32,
) -> QueryResult<Vec<Draft>> {
    drafts::table
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>("drafts.id IN (SELECT current_draft_id FROM draft_documents)"))
        .filter(drafts::host_id.eq(in_host_id))
        .filter(drafts::status.ne("deleted")).filter(drafts::doc_type.ne("config"))
        .filter(drafts::submitted_by.eq(other_user_id))
        .load(conn)
}


pub struct DraftFilter {
    pub status: Option<DraftStatus>,
    pub doc_type: Option<String>,
    pub author: Option<String>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub submitted_by: Option<i32>,
    pub host_id: i32,
}

impl From<DraftQuery> for DraftFilter {
    fn from(query: drafts_api::DraftQuery) -> Self {
        DraftFilter {
            status: query.status,
            doc_type: query.docType.clone(),
            author: query.author.clone(),
            date_from: query
                .dateFrom
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()),
            date_to: query
                .dateTo
                .as_deref()
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()),
            host_id: query.host_id.clone(),
            submitted_by: None,
        }
    }
}

pub fn get_drafts_filtered(
    conn: &mut SqliteConnection,
    filter: DraftFilter,
) -> QueryResult<Vec<Draft>> {
    let mut q = drafts::table.filter(diesel::dsl::sql::<diesel::sql_types::Bool>("drafts.id IN (SELECT current_draft_id FROM draft_documents)")).filter(drafts::status.ne("deleted")).filter(drafts::doc_type.ne("config")).into_boxed();

    q = q.filter(drafts::host_id.eq(filter.host_id));

    if let Some(status) = filter.status {
        log::info!("Setting Status: {:?}", status);
        q = q.filter(drafts::status.eq(status));
    }

    if let Some(uid) = filter.submitted_by {
        log::info!("Setting Submitted By: {}", uid);
        q = q.filter(drafts::submitted_by.eq(uid));
    }

       if let Some(author) = filter.author {
        log::info!("Setting Author: {}", author);
        q = q.filter(drafts::author.like(format!("{}%",author)));
    }

    if let Some(doc_type) = filter.doc_type {
        log::info!("Settings doc_type: '{}'", doc_type);

        if doc_type != "" {
            q = q.filter(drafts::doc_type.eq(doc_type));
        }
    }

    //use chrono::{NaiveDateTime};

    if let Some(date) = filter.date_from {
        let start = date.and_hms_opt(0, 0, 0).unwrap();
        q = q.filter(drafts::submitted_at.ge(start));
    }

    if let Some(date) = filter.date_to {
        
        let end = date.and_hms_opt(0, 0, 0).unwrap();
        log::info!("Date To: {}", date);
        q = q.filter(drafts::submitted_at.le(end));
    }
    // Add Order By clause to sort by submitted_at in descending order
    q = q.order(drafts::submitted_at.desc());
    

    q.load(conn)
}

#[allow(dead_code)]


pub fn _get_drafts_by_status(
    conn: &mut SqliteConnection,
    _filter: DraftFilter,
    other_user_id: Option<i32>,
) -> QueryResult<Vec<Draft>> {
    let mut query = drafts::table
        .filter(diesel::dsl::sql::<diesel::sql_types::Bool>("drafts.id IN (SELECT current_draft_id FROM draft_documents)"))
        .filter(drafts::status.eq("approved"))
        .into_boxed();

    if let Some(uid) = other_user_id {
        query = query.filter(drafts::submitted_by.eq(uid));
    }

    query.load(conn)
}

// READ single
pub fn get_draft(conn: &mut SqliteConnection, in_draft_id: i32) -> QueryResult<Draft> {
    drafts::table.find(super::draft_revisions::head(conn, in_draft_id)?).first(conn)
}

// UPDATE
pub fn update_draft(
    conn: &mut SqliteConnection,
    in_draft_id: i32,
    updated: &NewDraft,
) -> QueryResult<Draft> {
    super::draft_revisions::append(conn, in_draft_id, updated, updated.submitted_by.unwrap_or(0), "edit")
}

pub fn delete_drafts(conn: &mut SqliteConnection, ids: &[i32], host_id: i32) -> QueryResult<usize> {
 delete_drafts_by(conn,ids,host_id,None)
}

pub fn delete_drafts_by(conn: &mut SqliteConnection, ids: &[i32], host_id: i32, actor: Option<i32>) -> QueryResult<usize> {
 conn.transaction(|conn| {
 diesel::sql_query("UPDATE draft_documents SET current_draft_id = current_draft_id WHERE 0").execute(conn)?;
 let mut count = 0;
 for id in ids {
  let draft = match get_draft(conn,*id).optional()? {Some(d) => d, None => continue};
  if draft.host_id != host_id || draft.status == "deleted" || draft.doc_type == DocType::Config {continue;}
  super::draft_revisions::change(conn,*id,actor,"delete",|p|p.status=Some("deleted".into()))?;
  count += 1;
 }
 Ok(count)
 })
}

pub fn submit_draft(conn: &mut SqliteConnection, id: i32) -> QueryResult<Draft> {
 submit_draft_by(conn,id,None)
}
pub fn submit_draft_by(conn: &mut SqliteConnection, id: i32, actor: Option<i32>) -> QueryResult<Draft> {
 super::draft_revisions::change(conn,id,actor,"submit",|p| {
 p.status=Some("submitted".into()); p.submitted_at=Some(chrono::Utc::now().naive_utc());
 })
}
pub fn request_changes(conn: &mut SqliteConnection, id: i32, actor: i32, notes: &str) -> QueryResult<Draft> {
 super::draft_revisions::change(conn,id,Some(actor),"request_changes",|p| {
 p.status=Some("changes_requested".into()); p.reviewed_by=Some(actor);
 p.review_notes=Some(notes.into()); p.reviewed_at=Some(chrono::Utc::now().naive_utc());
 })
}
pub(crate) fn draft_has_story_location_request(draft: &Draft) -> bool {
 draft.doc_type == DocType::Experiment && draft.meta.as_ref().is_some_and(|meta| {
  meta.0["experiment_id"].as_str().is_some_and(|id| id.starts_with("raft-story-enter-"))
   && meta.0.get("private_story_location").is_some()
 })
}
pub fn approve_draft(conn: &mut SqliteConnection, id: i32, actor: i32) -> QueryResult<Draft> {
 conn.transaction(|conn| {
  let draft = get_draft(conn, id)?;
  if draft_has_story_location_request(&draft) {
   return Err(diesel::result::Error::RollbackTransaction);
  }
  super::draft_revisions::change(conn,id,Some(actor),"approve",|p| {
   p.status=Some("approved".into()); p.reviewed_by=Some(actor); p.reviewed_at=Some(chrono::Utc::now().naive_utc());
  })
 })
}
pub fn approve_drafts(conn: &mut SqliteConnection, ids: &[i32], actor: i32) -> QueryResult<usize> {
 conn.transaction(|conn| {
 diesel::sql_query("UPDATE draft_documents SET current_draft_id = current_draft_id WHERE 0").execute(conn)?; for id in ids {approve_draft(conn,*id,actor)?;} Ok(ids.len()) })
}
pub fn deploy_draft(conn: &mut SqliteConnection, id: i32, actor: i32) -> QueryResult<Draft> {
 super::draft_revisions::change(conn,id,Some(actor),"publish",|p| {
 p.status=Some("deployed".into()); p.reviewed_by=Some(actor); p.reviewed_at=Some(chrono::Utc::now().naive_utc());
 })
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    use crate::services::draft_service::DraftService;
    use diesel::connection::SimpleConnection;

    #[test]
    fn soft_delete_preserves_rows_and_hides_them_from_lists() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-01-04-170231_drafts/up.sql")).unwrap();
        conn.batch_execute(include_str!("../../migrations/2026-02-28-153103_addHostIdDraft/up.sql")).unwrap();
        conn.batch_execute("INSERT INTO drafts (id, doc_type, title, body_md, submitted_by, host_id)
            VALUES (1, 'recipe', 'Delete me', 'Retained body', 7, 1),
                   (2, 'recipe', 'Keep me', '', 7, 1),
                   (3, 'recipe', 'Other host', '', 7, 2),
                   (4, 'recipe', 'Also delete', '', 7, 1);").unwrap();

        conn.batch_execute(include_str!("../../migrations/2026-11-05-000001_draft_revisions/up.sql")).unwrap();
        crate::test_support::db::install_draft_graph(&mut conn);
        assert_eq!(delete_drafts(&mut conn, &[1, 3, 4, 999], 1).unwrap(), 2);
        let deleted = get_draft(&mut conn, 1).unwrap();
        assert_eq!(deleted.status, "deleted");
        assert_eq!(deleted.body_md, "Retained body");
        assert_eq!(get_draft(&mut conn, 3).unwrap().status, "draft");
        assert_eq!(delete_drafts(&mut conn, &[1, 4], 1).unwrap(), 0);
        assert_eq!(delete_drafts(&mut conn, &[], 1).unwrap(), 0);

        let query: DraftQuery = serde_json::from_value(serde_json::json!({"host_id": 1})).unwrap();
        let listed = get_drafts_filtered(&mut conn, DraftFilter::from(query)).unwrap();
        assert_eq!(listed.iter().map(|d| d.id).collect::<Vec<_>>(), vec![2]);
        let mine = get_drafts_for_user(&mut conn, 7, 1).unwrap();
        assert_eq!(mine.iter().map(|d| d.id).collect::<Vec<_>>(), vec![2]);
        let member_list = DraftService::get_draft_list_for_user(&mut conn, 1, 7).unwrap();
        assert_eq!(member_list.iter().map(|d| d.id).collect::<Vec<_>>(), vec![2]);
        assert_eq!(_get_drafts(&mut conn).unwrap().len(), 2);
    }
}
