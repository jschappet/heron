use crate::{errors::app_error::AppError, models::pantry::*};
use diesel::{
    prelude::*,
    sql_query,
    sql_types::{Bool, Double, Integer, Text},
};

pub fn read(conn: &mut SqliteConnection, host: i32) -> Result<Pantry, AppError> {
    conn.transaction(|conn| Ok(Pantry {
  categories: sql_query("SELECT id, name, audit_month FROM pantry_categories WHERE host_id=? ORDER BY name").bind::<Integer,_>(host).load(conn)?,
  locations: sql_query("SELECT id, name FROM pantry_locations WHERE host_id=? ORDER BY name").bind::<Integer,_>(host).load(conn)?,
  items: sql_query("SELECT i.id,i.name,i.category_id,i.target_lbs,i.is_sproutable,COALESCE(SUM(b.quantity_lbs),0.0) AS current_stock_lbs,MAX(0.0,i.target_lbs-COALESCE(SUM(b.quantity_lbs),0.0)) AS amount_to_buy_lbs,ROUND(COALESCE(SUM(b.quantity_lbs),0.0)/i.target_lbs*100,1) AS percent_stocked FROM pantry_items i LEFT JOIN pantry_batches b ON b.item_id=i.id AND b.host_id=i.host_id WHERE i.host_id=? GROUP BY i.id ORDER BY i.name").bind::<Integer,_>(host).load(conn)?,
  batches: sql_query("SELECT b.*,i.name AS item_name,l.name AS location_name FROM pantry_batches b JOIN pantry_items i ON i.id=b.item_id AND i.host_id=b.host_id JOIN pantry_locations l ON l.id=b.location_id AND l.host_id=b.host_id WHERE b.host_id=? AND b.quantity_lbs>0 ORDER BY b.is_opened DESC,b.expiration_date,b.purchase_date,b.id").bind::<Integer,_>(host).load(conn)?,
  history: sql_query("SELECT c.*,i.name AS item_name FROM pantry_consumption c JOIN pantry_batches b ON b.id=c.batch_id AND b.host_id=c.host_id JOIN pantry_items i ON i.id=b.item_id AND i.host_id=b.host_id WHERE c.host_id=? ORDER BY c.id DESC LIMIT 100").bind::<Integer,_>(host).load(conn)?,
 }))
}
fn changed(n: usize) -> Result<(), AppError> {
    if n != 1 {
        return Err(AppError::BadRequest("Record is unavailable on this site, or there is insufficient stock. Refresh and try again.".into()));
    }
    Ok(())
}
pub fn execute(
    conn: &mut SqliteConnection,
    host: i32,
    actor: i32,
    command: PantryCommand,
) -> Result<(), AppError> {
    // SQLite foreign-key enforcement is connection-local, including pooled connections.
    sql_query("PRAGMA foreign_keys=ON").execute(conn)?;
    conn.immediate_transaction(|conn| {
  use PantryCommand::*;
  match command {
   Seed => seed(conn, host)?,
   Category { name, audit_month } => { sql_query("INSERT INTO pantry_categories(host_id,name,audit_month) VALUES(?,?,?)").bind::<Integer,_>(host).bind::<Text,_>(name.trim()).bind::<Integer,_>(audit_month).execute(conn)?; },
   Location { name } => { sql_query("INSERT INTO pantry_locations(host_id,name) VALUES(?,?)").bind::<Integer,_>(host).bind::<Text,_>(name.trim()).execute(conn)?; },
   Item { name, category_id, target_lbs, is_sproutable } => {
    changed(sql_query("INSERT INTO pantry_items(host_id,name,category_id,target_lbs,is_sproutable) SELECT ?,?,?,?,? WHERE EXISTS(SELECT 1 FROM pantry_categories WHERE host_id=? AND id=?)").bind::<Integer,_>(host).bind::<Text,_>(name.trim()).bind::<Integer,_>(category_id).bind::<Double,_>(target_lbs).bind::<Bool,_>(is_sproutable).bind::<Integer,_>(host).bind::<Integer,_>(category_id).execute(conn)?)?;
   },
   Target { item_id, target_lbs } => { changed(sql_query("UPDATE pantry_items SET target_lbs=? WHERE host_id=? AND id=?").bind::<Double,_>(target_lbs).bind::<Integer,_>(host).bind::<Integer,_>(item_id).execute(conn)?)?; },
   Batch { item_id, location_id, quantity_lbs, purchase_date, expiration_date, container_type, is_opened, notes } => {
    changed(sql_query("INSERT INTO pantry_batches(host_id,item_id,location_id,quantity_lbs,purchase_date,expiration_date,container_type,is_opened,notes) SELECT ?,?,?,?,?,?,?,?,? WHERE EXISTS(SELECT 1 FROM pantry_items WHERE host_id=? AND id=?) AND EXISTS(SELECT 1 FROM pantry_locations WHERE host_id=? AND id=?)")
     .bind::<Integer,_>(host).bind::<Integer,_>(item_id).bind::<Integer,_>(location_id).bind::<Double,_>(quantity_lbs).bind::<Text,_>(purchase_date).bind::<Text,_>(expiration_date).bind::<Text,_>(container_type).bind::<Bool,_>(is_opened).bind::<Text,_>(notes).bind::<Integer,_>(host).bind::<Integer,_>(item_id).bind::<Integer,_>(host).bind::<Integer,_>(location_id).execute(conn)?)?;
   },
   Move { batch_id, location_id, is_opened } => { changed(sql_query("UPDATE pantry_batches SET location_id=?,is_opened=? WHERE host_id=? AND id=? AND EXISTS(SELECT 1 FROM pantry_locations WHERE host_id=? AND id=?)").bind::<Integer,_>(location_id).bind::<Bool,_>(is_opened).bind::<Integer,_>(host).bind::<Integer,_>(batch_id).bind::<Integer,_>(host).bind::<Integer,_>(location_id).execute(conn)?)?; },
   Consume { batch_id, amount_lbs, action_type } => {
    changed(sql_query("UPDATE pantry_batches SET quantity_lbs=quantity_lbs-? WHERE host_id=? AND id=? AND quantity_lbs>=?").bind::<Double,_>(amount_lbs).bind::<Integer,_>(host).bind::<Integer,_>(batch_id).bind::<Double,_>(amount_lbs).execute(conn)?)?;
    sql_query("INSERT INTO pantry_consumption(host_id,batch_id,amount_lbs,action_type,actor_user_id) VALUES(?,?,?,?,?)").bind::<Integer,_>(host).bind::<Integer,_>(batch_id).bind::<Double,_>(amount_lbs).bind::<Text,_>(action_type).bind::<Integer,_>(actor).execute(conn)?;
   }
  } Ok(())
 }).map_err(|error| match error {
  AppError::Db(diesel::result::Error::DatabaseError(diesel::result::DatabaseErrorKind::UniqueViolation, _)) => AppError::BadRequest("That name already exists on this site.".into()),
  other => other,
 })
}
fn seed(conn: &mut SqliteConnection, host: i32) -> Result<(), AppError> {
    for (name, month) in [
        ("Traditional Grains", 3),
        ("Legumes & Beans", 2),
        ("Survival Seeds", 1),
        ("Additives & Baking", 6),
    ] {
        sql_query("INSERT INTO pantry_categories(host_id,name,audit_month) VALUES(?,?,?) ON CONFLICT(host_id,name) DO NOTHING").bind::<Integer,_>(host).bind::<Text,_>(name).bind::<Integer,_>(month).execute(conn)?;
    }
    for name in [
        "Active Kitchen Cabinet",
        "Deep Storage (5-Gal Buckets)",
        "Sprouting Shelf",
    ] {
        sql_query("INSERT INTO pantry_locations(host_id,name) VALUES(?,?) ON CONFLICT(host_id,name) DO NOTHING").bind::<Integer,_>(host).bind::<Text,_>(name).execute(conn)?;
    }
    for (name, category, target, sproutable) in [
        ("Idli / Dosa Rice", "Traditional Grains", 300.0, false),
        (
            "Basmati / Sona Masoori Rice",
            "Traditional Grains",
            300.0,
            false,
        ),
        ("Whole Wheat Berries", "Traditional Grains", 150.0, true),
        (
            "Whole Pearl/Finger Millet (Ragi/Bajra)",
            "Traditional Grains",
            50.0,
            true,
        ),
        ("Garbanzo Beans (Chickpeas)", "Legumes & Beans", 200.0, true),
        ("Urad Dal", "Legumes & Beans", 120.0, false),
        ("Whole Green Mung Beans", "Legumes & Beans", 120.0, true),
        ("Kidney / Black Beans", "Legumes & Beans", 100.0, false),
        ("Toor / Chana Dal", "Legumes & Beans", 60.0, false),
        ("Pumpkin Seeds (Pepitas)", "Survival Seeds", 75.0, true),
        ("Sunflower Seeds", "Survival Seeds", 75.0, true),
        ("Fenugreek Seeds (Methi)", "Additives & Baking", 5.0, false),
    ] {
        sql_query("INSERT INTO pantry_items(host_id,name,category_id,target_lbs,is_sproutable) SELECT ?,?,id,?,? FROM pantry_categories WHERE host_id=? AND name=? ON CONFLICT(host_id,name) DO NOTHING").bind::<Integer,_>(host).bind::<Text,_>(name).bind::<Double,_>(target).bind::<Bool,_>(sproutable).bind::<Integer,_>(host).bind::<Text,_>(category).execute(conn)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;
    fn database() -> SqliteConnection {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        conn.batch_execute("PRAGMA foreign_keys=ON; CREATE TABLE hosts(id INTEGER PRIMARY KEY); CREATE TABLE users(id INTEGER PRIMARY KEY); INSERT INTO hosts VALUES(1),(2); INSERT INTO users VALUES(1);").unwrap();
        conn.batch_execute(include_str!(
            "../../migrations/2026-10-31-000000_pantry/up.sql"
        ))
        .unwrap();
        conn
    }
    fn batch(item_id: i32, location_id: i32, opened: bool, expires: &str) -> PantryCommand {
        PantryCommand::Batch {
            item_id,
            location_id,
            quantity_lbs: 10.0,
            purchase_date: "2026-01-01".into(),
            expiration_date: expires.into(),
            container_type: "Glass Jar".into(),
            is_opened: opened,
            notes: "Test".into(),
        }
    }
    fn consume(batch_id: i32, amount_lbs: f64) -> PantryCommand {
        PantryCommand::Consume {
            batch_id,
            amount_lbs,
            action_type: "Cooking".into(),
        }
    }
    #[test]
    fn pantry_seed_is_scoped_repeatable_and_preserves_targets() {
        let mut c = database();
        execute(&mut c, 1, 1, PantryCommand::Seed).unwrap();
        let p = read(&mut c, 1).unwrap();
        assert_eq!(p.items.len(), 12);
        assert_eq!(p.categories.len(), 4);
        assert_eq!(p.locations.len(), 3);
        assert!(
            p.items
                .iter()
                .all(|i| i.current_stock_lbs == 0.0 && i.amount_to_buy_lbs == i.target_lbs)
        );
        assert_eq!(p.items.iter().map(|i| i.target_lbs).sum::<f64>(), 1555.0);
        execute(
            &mut c,
            1,
            1,
            PantryCommand::Target {
                item_id: p.items[0].id,
                target_lbs: 42.0,
            },
        )
        .unwrap();
        execute(&mut c, 1, 1, PantryCommand::Seed).unwrap();
        assert_eq!(read(&mut c, 1).unwrap().items[0].target_lbs, 42.0);
        assert!(read(&mut c, 2).unwrap().items.is_empty());
    }
    #[test]
    fn pantry_consumption_is_atomic_and_cannot_overdraw_or_cross_sites() {
        let mut c = database();
        execute(&mut c, 1, 1, PantryCommand::Seed).unwrap();
        execute(&mut c, 2, 1, PantryCommand::Seed).unwrap();
        let p = read(&mut c, 1).unwrap();
        let other = read(&mut c, 2).unwrap();
        assert!(
            execute(
                &mut c,
                1,
                1,
                batch(other.items[0].id, p.locations[0].id, false, "2027-01-01")
            )
            .is_err()
        );
        assert!(
            execute(
                &mut c,
                1,
                1,
                batch(p.items[0].id, other.locations[0].id, false, "2027-01-01")
            )
            .is_err()
        );
        execute(
            &mut c,
            1,
            1,
            batch(p.items[0].id, p.locations[0].id, false, "2027-01-01"),
        )
        .unwrap();
        let id = read(&mut c, 1).unwrap().batches[0].id;
        assert!(execute(&mut c, 2, 1, consume(id, 1.0)).is_err());
        assert!(execute(&mut c, 1, 1, consume(id, 11.0)).is_err());
        assert!(execute(&mut c, 1, 999, consume(id, 2.0)).is_err());
        let p = read(&mut c, 1).unwrap();
        assert_eq!(p.batches[0].quantity_lbs, 10.0);
        assert!(p.history.is_empty());
        execute(&mut c, 1, 1, consume(id, 3.0)).unwrap();
        let p = read(&mut c, 1).unwrap();
        assert_eq!(p.batches[0].quantity_lbs, 7.0);
        assert_eq!(p.history[0].amount_lbs, 3.0);
        assert_eq!(p.items[0].current_stock_lbs, 7.0);
        execute(&mut c, 1, 1, consume(id, 7.0)).unwrap();
        let p = read(&mut c, 1).unwrap();
        assert!(p.batches.is_empty());
        assert_eq!(p.history.len(), 2);
    }
    #[test]
    fn pantry_rotation_and_deficits_follow_remaining_stock() {
        let mut c = database();
        execute(&mut c, 1, 1, PantryCommand::Seed).unwrap();
        let p = read(&mut c, 1).unwrap();
        for (opened, expires) in [
            (false, "2027-01-01"),
            (true, "2028-01-01"),
            (false, "2026-12-01"),
        ] {
            execute(
                &mut c,
                1,
                1,
                batch(p.items[0].id, p.locations[0].id, opened, expires),
            )
            .unwrap();
        }
        let p = read(&mut c, 1).unwrap();
        assert!(p.batches[0].is_opened);
        assert_eq!(p.batches[1].expiration_date, "2026-12-01");
        assert_eq!(p.items[0].current_stock_lbs, 30.0);
        assert_eq!(p.items[0].amount_to_buy_lbs, p.items[0].target_lbs - 30.0);
        c.batch_execute(include_str!(
            "../../migrations/2026-10-31-000000_pantry/down.sql"
        ))
        .unwrap();
    }
}
