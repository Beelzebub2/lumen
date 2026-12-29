use super::*;

fn last_seen(store: &Store, device: &Auth) -> u64 {
    store.db.query_row("SELECT seen FROM devices WHERE public=?", [&device.public], |r| r.get(0)).unwrap()
}

#[test]
fn forget_cancels_only_its_pair_codes_and_retries_preserve_new_codes() {
    let mut store = Store::open(":memory:").unwrap();
    let owner = store.account(1);
    let room = mailbox(&[1; 32]);
    let phone = auth(Role::Phone, &room, true);
    let pc = auth(Role::Pc, &room, false);
    let old = store.sign_in(&sign_in(&phone), &owner, 4).unwrap();
    let other_room = mailbox(&[2; 32]);
    let other_phone = auth(Role::Phone, &other_room, false);
    let other_pc = auth(Role::Pc, &other_room, false);
    let other = store.sign_in(&sign_in(&other_phone), &owner, 4).unwrap();
    let operator = store.issue("operator").unwrap();

    assert!(store.forget(&phone).unwrap());
    assert!(!store.enroll(&enrollment(&pc, old)).unwrap());
    assert!(store.enroll(&enrollment(&other_pc, other)).unwrap());
    let independent = auth(Role::Pc, &mailbox(&[3; 32]), false);
    assert!(store.enroll(&enrollment(&independent, operator)).unwrap());
    assert!(store.record_admission(&independent, None).unwrap());

    let new_phone = auth(Role::Phone, &room, false);
    let fresh = store.sign_in(&sign_in(&new_phone), &owner, 4).unwrap();
    assert!(store.forget(&phone).unwrap());
    assert!(store.enroll(&enrollment(&pc, fresh)).unwrap());
    assert!(allowed(&store, &pc) && allowed(&store, &new_phone));
}

#[test]
fn an_orphaned_partner_code_from_an_older_database_is_not_redeemable() {
    let mut store = Store::open(":memory:").unwrap();
    let owner = store.account(1);
    let room = mailbox(&[10; 32]);
    let phone = auth(Role::Phone, &room, true);
    let token = store.sign_in(&sign_in(&phone), &owner, 1).unwrap();
    // Existing state on upgrade: the enrollment was forgotten but its partner code remains.
    store.db.execute(&format!("{FORGET} WHERE mailbox=?"), [&room]).unwrap();
    assert!(!store.enroll(&enrollment(&auth(Role::Pc, &room, false), token)).unwrap());
    assert_eq!(store.db.query_row("SELECT COUNT(*) FROM tokens", [], |r| r.get::<_, u32>(0)).unwrap(), 0);
}

#[test]
fn forget_rolls_back_if_invitation_cleanup_cannot_finish() {
    let mut store = Store::open(":memory:").unwrap();
    let room = mailbox(&[4; 32]);
    let phone = auth(Role::Phone, &room, true);
    let owner = store.account(1);
    let token = store.sign_in(&sign_in(&phone), &owner, 1).unwrap();
    store.db.execute_batch(
        "CREATE TRIGGER stop_delete BEFORE DELETE ON tokens BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
    ).unwrap();
    assert!(store.forget(&phone).is_err());
    assert_eq!(store.device(&phone).unwrap(), Some(Some(owner)));
    assert!(last_seen(&store, &phone) > 0);
    store.db.execute_batch("DROP TRIGGER stop_delete").unwrap();
    assert!(store.enroll(&enrollment(&auth(Role::Pc, &room, false), token)).unwrap());
}

#[test]
fn evicting_an_unused_pair_also_cancels_its_partner_code() {
    let mut store = Store::open(":memory:").unwrap();
    let owner = store.account(1);
    let room = mailbox(&[5; 32]);
    let phone = auth(Role::Phone, &room, false);
    let old = store.sign_in(&sign_in(&phone), &owner, 1).unwrap();
    store.db.execute("UPDATE devices SET seen=1", []).unwrap();
    let next = auth(Role::Phone, &mailbox(&[6; 32]), false);
    let fresh = store.sign_in(&sign_in(&next), &owner, 1).unwrap();
    assert!(!store.enroll(&enrollment(&auth(Role::Pc, &room, false), old)).unwrap());
    assert!(store.enroll(&enrollment(&auth(Role::Pc, &next.mailbox, false), fresh)).unwrap());
}

#[test]
fn activity_matches_the_whole_binding_and_does_not_rewrite_the_same_day() {
    let mut store = Store::open(":memory:").unwrap();
    let owner = store.account(1);
    let mut phone = auth(Role::Phone, &mailbox(&[7; 32]), false);
    store.sign_in(&sign_in(&phone), &owner, 1).unwrap();
    store.db.execute("UPDATE devices SET seen=1", []).unwrap();
    assert!(!store.record_admission(&phone, None).unwrap());
    assert!(!store.record_admission(&phone, Some(store.account(2))).unwrap());
    phone.role = Role::Pc;
    assert!(!store.record_admission(&phone, Some(owner)).unwrap());
    phone.role = Role::Phone;
    let room = std::mem::replace(&mut phone.mailbox, mailbox(&[8; 32]));
    assert!(!store.record_admission(&phone, Some(owner)).unwrap());
    phone.mailbox = room;
    assert_eq!(last_seen(&store, &phone), 1);

    assert!(store.record_admission(&phone, Some(owner)).unwrap());
    let day = last_seen(&store, &phone);
    assert!(day > 1 && day % 86_400 == 0);
    store.db.execute_batch(
        "CREATE TRIGGER no_rewrite BEFORE UPDATE OF seen ON devices
         WHEN OLD.seen=NEW.seen BEGIN SELECT RAISE(ABORT,'duplicate day'); END;",
    ).unwrap();
    assert!(store.record_admission(&phone, Some(owner)).unwrap());
}

#[test]
fn activity_checked_before_forget_cannot_update_after_another_writer_repairs() {
    let dir = std::env::temp_dir().join(format!("lumen-admission-{}", lumen_link::to_hex(&random())));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("state.db");
    let mut initial = Store::open(path.to_str().unwrap()).unwrap();
    let mut writer = Store::open(path.to_str().unwrap()).unwrap();
    let owner = initial.account(1);
    let room = mailbox(&[9; 32]);
    let phone = auth(Role::Phone, &room, true);
    initial.sign_in(&sign_in(&phone), &owner, 1).unwrap();
    let admitted_owner = initial.device(&phone).unwrap().unwrap();

    // Fix the interleaving: the other connection forgets and re-pairs after our lookup.
    assert!(writer.forget(&phone).unwrap());
    let replacement = auth(Role::Phone, &room, false);
    writer.sign_in(&sign_in(&replacement), &owner, 1).unwrap();
    writer.db.execute("UPDATE devices SET seen=1 WHERE public=?", [&replacement.public]).unwrap();

    assert!(!initial.record_admission(&phone, admitted_owner).unwrap());
    assert_eq!(last_seen(&initial, &phone), 0);
    assert_eq!(last_seen(&initial, &replacement), 1);
    assert!(initial.record_admission(&replacement, Some(owner)).unwrap());
    drop((initial, writer));
    fs::remove_dir_all(dir).unwrap();
}
