//! Data-correctness guarantees of the collection (porting plan, Phase 1):
//! - moving staged cards into the collection is all or nothing (`commit_scan_tray`);
//! - a bulk change is all or nothing, and never merges away an entry an open trade holds;
//! - undoing a staged card never takes copies an open trade holds;
//! - the database itself refuses to delete or lower an entry below what open trades hold,
//!   while confirming a trade (which lets go of its entries first) still works.
//! Everything runs on temporary databases.

use card_server::cards_db::CardsDb;
use card_server::collection_db::{
    is_trade_held_violation, AddInventoryInput, BulkInventoryInput, CollectionDb,
};
use card_server::db::DbError;
use card_server::scryfall::{write_cards_db_atomic, ScryfallCard};
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};

struct Fixture {
    dir: PathBuf,
    cards: CardsDb,
    cdb: CollectionDb,
}

impl Fixture {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let catalog: Vec<ScryfallCard> = serde_json::from_str(
            r#"[
                {"id": "c-bolt", "name": "Lightning Bolt", "set": "sta", "set_name": "Mystical Archive",
                 "collector_number": "42", "rarity": "rare", "type_line": "Instant", "finishes": ["nonfoil", "foil"],
                 "prices": {"usd": "2.50"}},
                {"id": "c-shock", "name": "Shock", "set": "m21", "set_name": "Core Set 2021",
                 "collector_number": "159", "rarity": "common", "type_line": "Instant", "finishes": ["nonfoil"],
                 "prices": {"usd": "0.10"}},
                {"id": "c-opt", "name": "Opt", "set": "xln", "set_name": "Ixalan",
                 "collector_number": "65", "rarity": "common", "type_line": "Instant", "finishes": ["nonfoil"],
                 "prices": {"usd": "0.05"}}
            ]"#,
        )
        .unwrap();
        write_cards_db_atomic(&dir.join("cards_database.db"), &catalog, None).unwrap();
        let cards = CardsDb::new(dir.join("cards_database.db"));
        let cdb = CollectionDb::open(&dir.join("collection.db")).unwrap();
        Fixture { dir, cards, cdb }
    }

    fn raw(&self) -> Connection {
        Connection::open(self.dir.join("collection.db")).unwrap()
    }

    fn add(&self, name: &str, set_name: &str, number: &str, location: &str, qty: i64) -> i64 {
        let input = AddInventoryInput {
            game: Some("mtg".into()),
            card_id: None,
            card_name: Some(name.into()),
            set_name: Some(set_name.into()),
            set_code: None,
            card_number: Some(number.into()),
            rarity: None,
            type_line: None,
            mana_cost: None,
            colors: None,
            color_identity: None,
            price_usd: None,
            quantity: Some(qty),
            condition: Some("Near Mint".into()),
            finish: Some("regular".into()),
            location: Some(location.into()),
            tags: None,
        };
        self.cdb.add_inventory(&input, &self.cards).unwrap().id
    }

    fn qty(&self, id: i64) -> Option<i64> {
        self.cdb.get_inventory_item(id, &self.cards).unwrap().map(|i| i.quantity)
    }

    fn inventory_rows(&self) -> i64 {
        self.raw().query_row("SELECT COUNT(*) FROM inventory", [], |r| r.get(0)).unwrap()
    }

    fn stage(&self, card_id: &str, committed: Option<i64>) -> i64 {
        let info = self.cards.lookup_many(&[card_id.to_string()]).remove(card_id).unwrap();
        self.cdb
            .record_scan_tray(&format!("cap-{card_id}"), "st1", "f.jpg", &info, "Near Mint", "regular", "test", committed)
            .unwrap()
            .id
    }

    fn hold_in_trade(&self, inventory_id: i64, qty: i64) {
        self.cdb.add_to_trade("Friday trade", &[(inventory_id, Some(qty))], &self.cards).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn conflict(r: Result<impl std::fmt::Debug, DbError>) -> String {
    match r {
        Err(DbError::Conflict(m)) => m,
        other => panic!("expected a Conflict, got {other:?}"),
    }
}

/// Fail every insert into `inventory` once it holds a row: the second card of a move fails.
fn break_second_insert(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER test_fail_second_add BEFORE INSERT ON inventory
             WHEN (SELECT COUNT(*) FROM inventory) >= 1
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
}

#[test]
fn moving_staged_cards_is_all_or_nothing() {
    let f = Fixture::new("integrity-commit");
    for id in ["c-bolt", "c-shock", "c-opt"] {
        f.stage(id, None);
    }
    break_second_insert(&f.dir.join("collection.db"));

    assert!(f.cdb.commit_scan_tray(None, None, None, &f.cards).is_err());
    assert_eq!(f.inventory_rows(), 0, "a failed move must add nothing to the collection");
    assert_eq!(f.cdb.list_scan_tray(&f.cards).unwrap().len(), 3, "and keep every staged card");

    // Once the fault is gone, the same move adds each card exactly once
    f.raw().execute_batch("DROP TRIGGER test_fail_second_add").unwrap();
    let (entries, copies) = f.cdb.commit_scan_tray(None, None, None, &f.cards).unwrap();
    assert_eq!((entries, copies), (3, 3));
    assert_eq!(f.inventory_rows(), 3);
    assert!(f.cdb.list_scan_tray(&f.cards).unwrap().is_empty());
}

#[test]
fn bulk_merge_refuses_an_entry_a_trade_holds_and_changes_nothing() {
    let f = Fixture::new("integrity-bulk");
    let held = f.add("Lightning Bolt", "Mystical Archive", "42", "Binder", 2);
    let target = f.add("Lightning Bolt", "Mystical Archive", "42", "Box", 3);
    let other = f.add("Shock", "Core Set 2021", "159", "Binder", 1);
    f.hold_in_trade(held, 1);

    // `other` moves first and succeeds, then `held` would merge into `target`: refused, all rolled back
    let input = BulkInventoryInput {
        ids: vec![other, held],
        action: "location".into(),
        value: Some("Box".into()),
        deck_id: None,
        board: None,
    };
    let msg = conflict(f.cdb.bulk_inventory(&input, &f.cards));
    assert!(msg.contains("open trade"), "{msg}");

    assert_eq!(f.qty(held), Some(2), "the held entry stays");
    assert_eq!(f.qty(target), Some(3), "no copies were added to the target (they used to be duplicated)");
    let other_loc = f.cdb.get_inventory_item(other, &f.cards).unwrap().unwrap().location;
    assert_eq!(other_loc, "Binder", "the part that succeeded was rolled back");
}

#[test]
fn bulk_merge_without_a_trade_still_merges() {
    let f = Fixture::new("integrity-bulk-ok");
    let a = f.add("Lightning Bolt", "Mystical Archive", "42", "Binder", 2);
    let b = f.add("Lightning Bolt", "Mystical Archive", "42", "Box", 3);
    let input = BulkInventoryInput {
        ids: vec![a],
        action: "location".into(),
        value: Some("Box".into()),
        deck_id: None,
        board: None,
    };
    assert_eq!(f.cdb.bulk_inventory(&input, &f.cards).unwrap(), 1);
    assert_eq!(f.qty(a), None);
    assert_eq!(f.qty(b), Some(5));
}

#[test]
fn undoing_a_staged_card_keeps_copies_a_trade_holds() {
    let f = Fixture::new("integrity-undo");
    let entry = f.add("Lightning Bolt", "Mystical Archive", "42", "", 1);
    let tray_id = f.stage("c-bolt", Some(entry));
    f.hold_in_trade(entry, 1);

    let msg = conflict(f.cdb.remove_tray_item(tray_id, true));
    assert!(msg.contains("open trade"), "{msg}");
    assert_eq!(f.qty(entry), Some(1), "the held copy stays in the collection");
    assert_eq!(f.cdb.list_scan_tray(&f.cards).unwrap().len(), 1, "and the staged card stays too");
}

#[test]
fn database_refuses_to_remove_held_copies_but_confirm_still_works() {
    let f = Fixture::new("integrity-trigger");
    let entry = f.add("Lightning Bolt", "Mystical Archive", "42", "", 3);
    f.hold_in_trade(entry, 2);

    // A connection without this code's checks (and without the foreign-key pragma)
    let raw = f.raw();
    let lowered = raw.execute("UPDATE inventory SET quantity = 1 WHERE id = ?1", params![entry]);
    assert!(is_trade_held_violation(&lowered.unwrap_err()));
    let deleted = raw.execute("DELETE FROM inventory WHERE id = ?1", params![entry]);
    assert!(is_trade_held_violation(&deleted.unwrap_err()));
    // Down to exactly what is held is fine
    raw.execute("UPDATE inventory SET quantity = 2 WHERE id = ?1", params![entry]).unwrap();

    // Confirming lets go of the entry first, so the triggers don't stand in its way
    let trade = f.cdb.list_trades(&f.cards).unwrap().remove(0);
    let done = f.cdb.confirm_trade(trade.id, &trade.fingerprint, &f.cards).unwrap();
    assert_eq!(done.status, "done");
    assert_eq!(f.qty(entry), None, "both held copies left with the trade");
}
