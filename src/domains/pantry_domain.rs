use crate::{
    db::DbPool,
    errors::app_error::AppError,
    models::pantry::{Pantry, PantryCommand},
    services::pantry_service,
};
use chrono::NaiveDate;

pub struct PantryDomain {
    pool: DbPool,
}
impl PantryDomain {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
    pub fn read(&self, host: i32) -> Result<Pantry, AppError> {
        let mut conn = self
            .pool
            .get()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        pantry_service::read(&mut conn, host)
    }
    pub fn execute(&self, host: i32, actor: i32, command: PantryCommand) -> Result<(), AppError> {
        validate(&command)?;
        let mut conn = self
            .pool
            .get()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        pantry_service::execute(&mut conn, host, actor, command)
    }
}
fn invalid(message: &str) -> AppError {
    AppError::BadRequest(message.into())
}
fn positive(value: f64) -> Result<(), AppError> {
    if !value.is_finite() || value <= 0.0 || value > 1_000_000.0 {
        return Err(invalid(
            "Weight must be greater than zero and at most 1,000,000 lbs.",
        ));
    }
    Ok(())
}
fn name(value: &str) -> Result<(), AppError> {
    if value.trim().is_empty() || value.len() > 160 {
        return Err(invalid("Name must contain 1–160 characters."));
    }
    Ok(())
}
pub fn validate(command: &PantryCommand) -> Result<(), AppError> {
    use PantryCommand::*;
    match command {
        Seed | Move { .. } => {}
        Category {
            name: n,
            audit_month,
        } => {
            name(n)?;
            if !(1..=12).contains(audit_month) {
                return Err(invalid("Choose an audit month from 1 to 12."));
            }
        }
        Location { name: n } => name(n)?,
        Item {
            name: n,
            target_lbs,
            ..
        } => {
            name(n)?;
            positive(*target_lbs)?;
        }
        Target { target_lbs, .. } => positive(*target_lbs)?,
        Batch {
            quantity_lbs,
            purchase_date,
            expiration_date,
            container_type,
            notes,
            ..
        } => {
            positive(*quantity_lbs)?;
            for value in [purchase_date, expiration_date] {
                let date = NaiveDate::parse_from_str(value, "%Y-%m-%d")
                    .map_err(|_| invalid("Use a valid YYYY-MM-DD date."))?;
                if date.format("%Y-%m-%d").to_string() != *value {
                    return Err(invalid("Use YYYY-MM-DD dates."));
                }
            }
            if expiration_date < purchase_date {
                return Err(invalid("Expiration cannot precede purchase."));
            }
            if !["5-Gal Bucket", "Glass Jar", "Mylar Bag", "Original Sack"]
                .contains(&container_type.as_str())
            {
                return Err(invalid("Choose a supported container."));
            }
            if notes.len() > 4000 {
                return Err(invalid("Notes must be at most 4,000 characters."));
            }
        }
        Consume {
            amount_lbs,
            action_type,
            ..
        } => {
            positive(*amount_lbs)?;
            if ![
                "Cooking",
                "Sprouting",
                "Fermentation/Dosa",
                "Expired/Discarded",
            ]
            .contains(&action_type.as_str())
            {
                return Err(invalid("Choose a supported use."));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pantry_rejects_invalid_weights_dates_and_actions() {
        for amount in [0.0, -1.0, f64::NAN, f64::INFINITY, 1_000_001.0] {
            assert!(
                validate(&PantryCommand::Consume {
                    batch_id: 1,
                    amount_lbs: amount,
                    action_type: "Cooking".into()
                })
                .is_err()
            );
        }
        assert!(
            validate(&PantryCommand::Consume {
                batch_id: 1,
                amount_lbs: 1.0,
                action_type: "Unknown".into()
            })
            .is_err()
        );
        for date in ["2026-02-30", "2026-1-01", "2025-01-01"] {
            assert!(
                validate(&PantryCommand::Batch {
                    item_id: 1,
                    location_id: 1,
                    quantity_lbs: 1.0,
                    purchase_date: "2026-01-01".into(),
                    expiration_date: date.into(),
                    container_type: "Glass Jar".into(),
                    is_opened: false,
                    notes: String::new()
                })
                .is_err()
            );
        }
        assert!(
            validate(&PantryCommand::Category {
                name: " ".into(),
                audit_month: 1
            })
            .is_err()
        );
    }
}
