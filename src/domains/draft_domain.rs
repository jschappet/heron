use crate::db::DbPool;
use crate::errors::app_error::AppError;
use crate::models::draft_work;
use crate::models::drafts::{Draft, NewDraft};
use crate::services::draft_service::DraftService;
use crate::services::member_content_service::MemberContent;

#[derive(Clone)]
pub struct DraftDomain {
    pool: DbPool,
}

impl DraftDomain {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    fn conn(&self) -> Result<crate::db::DbConn, AppError> {
        self.pool.get().map_err(|e| AppError::User(e.to_string()))
    }

    pub fn get_draft_list_for_user(
        &self,
        host_id: i32,
        member_id: i32,
    ) -> Result<MemberContent, AppError> {
        let mut conn = self.conn()?;
        let list = DraftService::get_draft_list_for_user(&mut conn, host_id, member_id)?;
        Ok(MemberContent { draft_list: list })
    }

    pub fn create_draft(&self, new: &NewDraft) -> Result<Draft, AppError> {
        self.create_draft_with_id(new, None)
    }

    pub fn create_draft_with_id(
        &self,
        new: &NewDraft,
        document_id: Option<uuid::Uuid>,
    ) -> Result<Draft, AppError> {
        let mut conn = self.conn()?;

        conn.immediate_transaction(|conn| {
            let mut payload = new.clone();
            if payload.doc_type == "experiment" {
                let owner = payload.submitted_by.unwrap_or_default();
                crate::models::event_story::validate(conn, &mut payload.meta, None, document_id, payload.host_id, owner, owner)?;
            }
            let draft = DraftService::create_draft_with_id(conn, &payload, document_id).map_err(
                |error| match error {
                    diesel::result::Error::DatabaseError(
                        diesel::result::DatabaseErrorKind::UniqueViolation,
                        _,
                    ) => AppError::Conflict("Document identity already exists".into()),
                    other => AppError::from(other),
                },
            )?;
            draft_work::record_act_completion(conn, None, &draft)?;
            Ok(draft)
        })
    }
}
