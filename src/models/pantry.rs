use diesel::{
    QueryableByName,
    sql_types::{Bool, Double, Integer, Text},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, QueryableByName)]
pub struct Category {
    #[diesel(sql_type = Integer)]
    pub id: i32,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = Integer)]
    pub audit_month: i32,
}
#[derive(Debug, Serialize, QueryableByName)]
pub struct Location {
    #[diesel(sql_type = Integer)]
    pub id: i32,
    #[diesel(sql_type = Text)]
    pub name: String,
}
#[derive(Debug, Serialize, QueryableByName)]
pub struct Item {
    #[diesel(sql_type = Integer)]
    pub id: i32,
    #[diesel(sql_type = Integer)]
    pub category_id: i32,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = Double)]
    pub target_lbs: f64,
    #[diesel(sql_type = Bool)]
    pub is_sproutable: bool,
    #[diesel(sql_type = Double)]
    pub current_stock_lbs: f64,
    #[diesel(sql_type = Double)]
    pub amount_to_buy_lbs: f64,
    #[diesel(sql_type = Double)]
    pub percent_stocked: f64,
}
#[derive(Debug, Serialize, QueryableByName)]
pub struct Batch {
    #[diesel(sql_type = Integer)]
    pub id: i32,
    #[diesel(sql_type = Integer)]
    pub item_id: i32,
    #[diesel(sql_type = Integer)]
    pub location_id: i32,
    #[diesel(sql_type = Text)]
    pub item_name: String,
    #[diesel(sql_type = Text)]
    pub location_name: String,
    #[diesel(sql_type = Double)]
    pub quantity_lbs: f64,
    #[diesel(sql_type = Text)]
    pub purchase_date: String,
    #[diesel(sql_type = Text)]
    pub expiration_date: String,
    #[diesel(sql_type = Text)]
    pub container_type: String,
    #[diesel(sql_type = Bool)]
    pub is_opened: bool,
    #[diesel(sql_type = Text)]
    pub notes: String,
}
#[derive(Debug, Serialize, QueryableByName)]
pub struct Consumption {
    #[diesel(sql_type = Integer)]
    pub id: i32,
    #[diesel(sql_type = Integer)]
    pub batch_id: i32,
    #[diesel(sql_type = Text)]
    pub item_name: String,
    #[diesel(sql_type = Double)]
    pub amount_lbs: f64,
    #[diesel(sql_type = Text)]
    pub action_type: String,
    #[diesel(sql_type = Text)]
    pub logged_at: String,
    #[diesel(sql_type = Integer)]
    pub actor_user_id: i32,
}
#[derive(Serialize)]
pub struct Pantry {
    pub categories: Vec<Category>,
    pub locations: Vec<Location>,
    pub items: Vec<Item>,
    pub batches: Vec<Batch>,
    pub history: Vec<Consumption>,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PantryCommand {
    Seed,
    Category {
        name: String,
        audit_month: i32,
    },
    Location {
        name: String,
    },
    Item {
        name: String,
        category_id: i32,
        target_lbs: f64,
        is_sproutable: bool,
    },
    Target {
        item_id: i32,
        target_lbs: f64,
    },
    Batch {
        item_id: i32,
        location_id: i32,
        quantity_lbs: f64,
        purchase_date: String,
        expiration_date: String,
        container_type: String,
        is_opened: bool,
        notes: String,
    },
    Move {
        batch_id: i32,
        location_id: i32,
        is_opened: bool,
    },
    Consume {
        batch_id: i32,
        amount_lbs: f64,
        action_type: String,
    },
}
