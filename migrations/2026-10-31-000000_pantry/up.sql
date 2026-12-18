CREATE TABLE pantry_categories (
 id INTEGER PRIMARY KEY, host_id INTEGER NOT NULL REFERENCES hosts(id),
 name TEXT NOT NULL CHECK(length(trim(name)) > 0), audit_month INTEGER NOT NULL CHECK(audit_month BETWEEN 1 AND 12),
 UNIQUE(host_id, name), UNIQUE(host_id, id)
);
CREATE TABLE pantry_locations (
 id INTEGER PRIMARY KEY, host_id INTEGER NOT NULL REFERENCES hosts(id),
 name TEXT NOT NULL CHECK(length(trim(name)) > 0), UNIQUE(host_id, name), UNIQUE(host_id, id)
);
CREATE TABLE pantry_items (
 id INTEGER PRIMARY KEY, host_id INTEGER NOT NULL REFERENCES hosts(id),
 name TEXT NOT NULL CHECK(length(trim(name)) > 0), category_id INTEGER NOT NULL,
 target_lbs REAL NOT NULL CHECK(target_lbs > 0), is_sproutable BOOLEAN NOT NULL DEFAULT 0 CHECK(is_sproutable IN (0,1)),
 UNIQUE(host_id, name), UNIQUE(host_id, id),
 FOREIGN KEY(host_id, category_id) REFERENCES pantry_categories(host_id, id) ON DELETE RESTRICT
);
CREATE TABLE pantry_batches (
 id INTEGER PRIMARY KEY, host_id INTEGER NOT NULL REFERENCES hosts(id), item_id INTEGER NOT NULL, location_id INTEGER NOT NULL,
 quantity_lbs REAL NOT NULL CHECK(quantity_lbs >= 0), purchase_date TEXT NOT NULL, expiration_date TEXT NOT NULL,
 container_type TEXT NOT NULL CHECK(container_type IN ('5-Gal Bucket','Glass Jar','Mylar Bag','Original Sack')),
 is_opened BOOLEAN NOT NULL DEFAULT 0 CHECK(is_opened IN (0,1)), notes TEXT NOT NULL DEFAULT '',
 UNIQUE(host_id, id),
 FOREIGN KEY(host_id, item_id) REFERENCES pantry_items(host_id, id) ON DELETE RESTRICT,
 FOREIGN KEY(host_id, location_id) REFERENCES pantry_locations(host_id, id) ON DELETE RESTRICT
);
CREATE TABLE pantry_consumption (
 id INTEGER PRIMARY KEY, host_id INTEGER NOT NULL REFERENCES hosts(id), batch_id INTEGER NOT NULL,
 amount_lbs REAL NOT NULL CHECK(amount_lbs > 0),
 action_type TEXT NOT NULL CHECK(action_type IN ('Cooking','Sprouting','Fermentation/Dosa','Expired/Discarded')),
 actor_user_id INTEGER NOT NULL REFERENCES users(id), logged_at TEXT NOT NULL DEFAULT (datetime('now')),
 FOREIGN KEY(host_id, batch_id) REFERENCES pantry_batches(host_id, id) ON DELETE RESTRICT
);
CREATE INDEX pantry_batches_rotation ON pantry_batches(host_id, is_opened DESC, expiration_date, purchase_date, id);
CREATE INDEX pantry_batches_item ON pantry_batches(host_id, item_id);
CREATE INDEX pantry_consumption_history ON pantry_consumption(host_id, id DESC);
