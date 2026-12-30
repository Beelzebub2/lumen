//! Who may use the relay, and how much they used. No names, no messages, no addresses.
use hmac::{Hmac, KeyInit, Mac};
use lumen_link::relay::{now, random, Auth, Enrollment, Role, SignIn, SignInFailure};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path, time::Duration};

/// An account as the relay knows it: a provider-separated keyed identifier.
pub type Account = [u8; 32];

/// A pair that nobody used for this long gives way when its account signs in with a new one.
const UNUSED_AFTER: u64 = 30 * 86_400;

pub struct Store {
    db: Connection,
    key: [u8; 32],
}

fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Opens a file that only this user can read. It lies next to the database but not inside it, so a copy of the
/// database alone says nothing about which accounts it holds.
fn account_key(path: &Path) -> io::Result<[u8; 32]> {
    match fs::read(path) {
        Ok(key) => key
            .try_into()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "account.key is damaged")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let key = random();
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            io::Write::write_all(&mut options.open(path)?, &key)?;
            Ok(key)
        }
        Err(error) => Err(error),
    }
}

/// A forgotten pair may not connect again, and nothing says any more whose it was or when it was last used. Its random
/// keys stay, so that nobody takes them over and a phone that asks twice hears that it is done.
const FORGET: &str = "UPDATE devices SET revoked=1,account=NULL,seen=0";

impl Store {
    pub fn open(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        #[cfg(unix)]
        if path != ":memory:" {
            use std::{
                fs::{OpenOptions, Permissions},
                os::unix::fs::{OpenOptionsExt, PermissionsExt},
            };
            let db = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(path)
                .expect("open private state");
            db.set_permissions(Permissions::from_mode(0o600))
                .expect("restrict state");
        }
        let key = if path == ":memory:" {
            random()
        } else {
            account_key(&Path::new(path).with_file_name("account.key"))?
        };
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS tokens(hash BLOB PRIMARY KEY,label TEXT NOT NULL,expires INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS devices(id INTEGER PRIMARY KEY AUTOINCREMENT,public TEXT UNIQUE NOT NULL,
                label TEXT NOT NULL,role TEXT NOT NULL,mailbox TEXT NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);
            CREATE UNIQUE INDEX IF NOT EXISTS binding ON devices(mailbox,role) WHERE revoked=0;")?;
        // Version 1 adds accounts. Devices from before keep working: they came from the operator.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? < 1 {
            tx.execute_batch("ALTER TABLE tokens ADD COLUMN mailbox TEXT;
                ALTER TABLE tokens ADD COLUMN role TEXT;
                ALTER TABLE tokens ADD COLUMN account BLOB;
                ALTER TABLE devices ADD COLUMN account BLOB;
                ALTER TABLE devices ADD COLUMN seen INTEGER NOT NULL DEFAULT 0;
                CREATE TABLE usage(account BLOB NOT NULL,month INTEGER NOT NULL,bytes INTEGER NOT NULL,
                    PRIMARY KEY(account,month)) WITHOUT ROWID;
                CREATE TABLE blocked(account BLOB PRIMARY KEY) WITHOUT ROWID;
                PRAGMA user_version=1;")?;
        }
        // Version 2 preserves only a month-scoped, purpose-separated quota
        // marker after account erasure, never a linked account or device record.
        if tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? < 2 {
            tx.execute_batch("CREATE TABLE deleted_quota(month INTEGER NOT NULL, quota BLOB NOT NULL,
                bytes INTEGER NOT NULL CHECK(bytes>0), PRIMARY KEY(month,quota)) WITHOUT ROWID;
                PRAGMA user_version=2;")?;
        }
        tx.commit()?;
        Ok(Self { db, key })
    }

    pub fn account(&self, github: u64) -> Account {
        let mut hash = Hmac::<Sha256>::new_from_slice(&self.key).unwrap();
        hash.update(b"github:");
        hash.update(&github.to_be_bytes());
        hash.finalize().into_bytes().into()
    }

    pub fn google_account(&self, subject: &str) -> Account {
        let mut hash = Hmac::<Sha256>::new_from_slice(&self.key).unwrap();
        hash.update(b"google:");
        hash.update(subject.as_bytes());
        hash.finalize().into_bytes().into()
    }

    /// A single-use code from the operator, for any device.
    pub fn issue(&self, label: &str) -> rusqlite::Result<String> {
        self.db.execute("DELETE FROM tokens WHERE expires<=?1", [now()])?;
        let token = lumen_link::to_hex(&random());
        self.db.execute(
            "INSERT INTO tokens(hash,label,expires) VALUES(?,?,?)",
            params![token_hash(&token), label, now() + 600],
        )?;
        Ok(token)
    }

    pub fn enroll(&mut self, req: &Enrollment) -> rusqlite::Result<bool> {
        if !req.valid() {
            return Ok(false);
        }
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        type Row = (String, Option<String>, Option<String>, Option<Account>);
        let token: Option<Row> = tx
            .query_row(
                "DELETE FROM tokens WHERE hash=? AND expires>? RETURNING label,mailbox,role,account",
                params![token_hash(&req.token), now()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((label, mailbox, role, account)) = token else { return Ok(false) };
        let fits = match (mailbox.as_deref(), role.as_deref(), account.as_ref()) {
            (None, None, None) => true, // An unbound, one-use code from the operator.
            (Some(room), Some(role), Some(owner)) if room == req.mailbox && role == req.role.name() => {
                // Older relays could leave a partner code behind after its pair was forgotten.
                // Check the opposite, still-active enrollment in the same transaction that consumes the code.
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM devices WHERE mailbox=? AND role=? AND account=? AND revoked=0)",
                    params![room, req.role.peer().name(), owner],
                    |r| r.get(0),
                )?
            }
            _ => false,
        };
        let added = fits && add(&tx, &req.public, &label, req.role, &req.mailbox, account.as_ref())?;
        tx.commit()?;
        Ok(added)
    }

    /// Enrolls a device for someone who signed in, and returns the code for the other half of the pair.
    pub fn sign_in(&mut self, req: &SignIn, account: &Account, pairs: u32) -> Result<String, SignInFailure> {
        self.try_sign_in(req, account, pairs, "github").unwrap_or(Err(SignInFailure::Busy))
    }
    pub fn sign_in_google(&mut self, req: &SignIn, account: &Account, pairs: u32) -> Result<String, SignInFailure> {
        self.try_sign_in(req, account, pairs, "google").unwrap_or(Err(SignInFailure::Busy))
    }
    fn try_sign_in(&mut self, req: &SignIn, account: &Account, pairs: u32, label: &str) -> rusqlite::Result<Result<String, SignInFailure>> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT 1 FROM blocked WHERE account=?", [account], |_| Ok(())).optional()?.is_some() {
            return Ok(Err(SignInFailure::Blocked));
        }
        let others: u32 = tx.query_row(
            "SELECT COUNT(DISTINCT mailbox) FROM devices WHERE account=? AND revoked=0 AND mailbox<>?",
            params![account, req.mailbox],
            |r| r.get(0),
        )?;
        if others >= pairs {
            let unused: Option<String> = tx
                .query_row(
                    "SELECT mailbox FROM devices WHERE account=? AND revoked=0 AND mailbox<>?
                     GROUP BY mailbox HAVING MAX(seen)<? ORDER BY MAX(seen) LIMIT 1",
                    params![account, req.mailbox, now().saturating_sub(UNUSED_AFTER)],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(unused) = unused.filter(|_| others == pairs) else {
                return Ok(Err(SignInFailure::TooManyPairs));
            };
            tx.execute(&format!("{FORGET} WHERE mailbox=? AND account=?"), params![unused, account])?;
            tx.execute("DELETE FROM tokens WHERE mailbox=? AND account=?", params![unused, account])?;
        }
        if !add(&tx, &req.public, label, req.role, &req.mailbox, Some(account))? {
            return Ok(Err(SignInFailure::Denied));
        }
        tx.execute("DELETE FROM tokens WHERE expires<=? OR (account=? AND mailbox=?)", params![now(), account, req.mailbox])?;
        let token = lumen_link::to_hex(&random());
        tx.execute(
            "INSERT INTO tokens(hash,label,expires,mailbox,role,account) VALUES(?,?,?,?,?,?)",
            params![token_hash(&token), label, now() + 600, req.mailbox, req.role.peer().name(), account],
        )?;
        tx.commit()?;
        Ok(Ok(token))
    }

    /// The account of an enrolled device. The outer None means that it may not connect.
    pub fn device(&self, a: &Auth) -> rusqlite::Result<Option<Option<Account>>> {
        self.db
            .query_row(
                "SELECT account FROM devices WHERE public=? AND role=? AND mailbox=? AND revoked=0",
                params![a.public, a.role.name(), a.mailbox],
                |r| r.get(0),
            )
            .optional()
    }
    /// Record just the day, after admission. The binding may have changed since the first check.
    pub fn record_admission(&self, a: &Auth, account: Option<Account>) -> rusqlite::Result<bool> {
        let day = now() / 86_400 * 86_400;
        let changed = self.db.execute(
            "UPDATE devices SET seen=?1 WHERE public=?2 AND role=?3 AND mailbox=?4
             AND revoked=0 AND account IS ?5 AND seen<>?1",
            params![day, a.public, a.role.name(), a.mailbox, account],
        )?;
        // An already-recorded day needs no write. Distinguish it from a binding that disappeared.
        Ok(changed != 0 || self.device(a)? == Some(account))
    }

    pub fn forget(&mut self, a: &Auth) -> rusqlite::Result<bool> {
        if a.role != Role::Phone || !a.forget {
            return Ok(false);
        }
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(revoked) = tx
            .query_row(
                "SELECT revoked FROM devices WHERE public=? AND mailbox=? AND role='phone'",
                params![a.public, a.mailbox],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
        else {
            return Ok(false);
        };
        // A retry after a lost acknowledgment must never revoke a later enrollment.
        if !revoked {
            tx.execute(&format!("{FORGET} WHERE mailbox=?"), [&a.mailbox])?;
            tx.execute("DELETE FROM tokens WHERE mailbox=?", [&a.mailbox])?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// One purpose-separated HMAC for a verified owner and UTC month. The
    /// deletion ledger stores neither the owner hash nor any device reference.
    fn quota_key(&self, owner: &Account, month: i64) -> [u8; 32] {
        let mut hash = Hmac::<Sha256>::new_from_slice(&self.key).unwrap();
        hash.update(b"phonedesksync:deleted-quota:v1:");
        hash.update(&month.to_be_bytes());
        hash.update(owner);
        hash.finalize().into_bytes().into()
    }

    /// Called only for a freshly verified owner, with any live accounting
    /// snapshot locked by the caller. Erase every linked account record and
    /// retain only consumed allowance (capped at the limit) until month reset.
    /// A separately justified permanent abuse block is not erased here.
    pub(crate) fn delete_associated_data(&mut self, owner: &Account, month: i64, pending: u64, allowance: u64) -> rusqlite::Result<()> {
        if *owner == [0; 32] { return Err(rusqlite::Error::InvalidQuery); }
        let quota = self.quota_key(owner, month);
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let linked: Option<i64> = tx.query_row("SELECT bytes FROM usage WHERE account=? AND month=?", params![owner, month], |row| row.get(0)).optional()?;
        let retained: Option<i64> = tx.query_row("SELECT bytes FROM deleted_quota WHERE month=? AND quota=?", params![month, quota], |row| row.get(0)).optional()?;
        let consumed = (linked.unwrap_or(0).max(0) as u64)
            .saturating_add(retained.unwrap_or(0).max(0) as u64).saturating_add(pending)
            .min(allowance).min(i64::MAX as u64) as i64;
        tx.execute("DELETE FROM deleted_quota WHERE month<?", [month])?;
        if consumed > 0 {
            tx.execute("INSERT INTO deleted_quota(month,quota,bytes) VALUES(?,?,?) ON CONFLICT(month,quota) DO UPDATE SET bytes=excluded.bytes", params![month, quota, consumed])?;
        } else {
            tx.execute("DELETE FROM deleted_quota WHERE month=? AND quota=?", params![month, quota])?;
        }
        tx.execute("DELETE FROM tokens WHERE account=?", [owner])?;
        tx.execute("DELETE FROM devices WHERE account=?", [owner])?;
        tx.execute("DELETE FROM usage WHERE account=?", [owner])?;
        tx.commit()
    }

    pub fn revoke(&self, id: i64) -> rusqlite::Result<usize> {
        self.db.execute("UPDATE devices SET revoked=1 WHERE id=? AND revoked=0", [id])
    }
    /// Shuts out the account a device belongs to, with all its devices. False when it has no account.
    pub fn block(&mut self, id: i64) -> rusqlite::Result<bool> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account: Option<Option<Account>> =
            tx.query_row("SELECT account FROM devices WHERE id=?", [id], |r| r.get(0)).optional()?;
        let Some(Some(account)) = account else { return Ok(false) };
        tx.execute("INSERT OR IGNORE INTO blocked VALUES(?)", [account])?;
        tx.execute("DELETE FROM tokens WHERE account=?", [account])?;
        tx.execute("UPDATE devices SET revoked=1 WHERE account=?", [account])?;
        tx.commit()?;
        Ok(true)
    }

    pub fn list(&self) -> rusqlite::Result<()> {
        let mut query = self.db.prepare("SELECT id,role,label,revoked,account FROM devices ORDER BY id")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            // Enough of the hash to see which devices belong together.
            let account = row.get::<_, Option<Account>>(4)?.map(|a| format!(" {}", lumen_link::to_hex(&a[..4])));
            println!(
                "{} {} {} {}{}",
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                if row.get::<_, bool>(3)? { "revoked" } else { "active" },
                row.get::<_, String>(2)?,
                account.unwrap_or_default()
            );
        }
        Ok(())
    }

    /// Changes whenever another program, such as `lumen-relay revoke`, writes to the database.
    pub fn version(&self) -> rusqlite::Result<i64> {
        self.db.pragma_query_value(None, "data_version", |row| row.get(0))
    }

    pub fn used(&self, account: &Account, month: i64) -> rusqlite::Result<u64> {
        let bytes: Option<i64> = self
            .db
            .query_row("SELECT bytes FROM usage WHERE account=? AND month=?", params![account, month], |r| r.get(0))
            .optional()?;
        Ok(bytes.unwrap_or(0).max(0) as u64)
    }
    /// Current enforcement data only: linked traffic plus a deletion marker
    /// for the same month. Never consult a marker from a previous month.
    pub(crate) fn quota_used(&self, account: &Account, month: i64) -> rusqlite::Result<u64> {
        let quota = self.quota_key(account, month);
        let retained: Option<i64> = self.db.query_row("SELECT bytes FROM deleted_quota WHERE month=? AND quota=?", params![month, quota], |row| row.get(0)).optional()?;
        Ok(self.used(account, month)?.saturating_add(retained.unwrap_or(0).max(0) as u64))
    }
    pub(crate) fn purge_quota(&self, month: i64) -> rusqlite::Result<()> {
        self.db.execute("DELETE FROM deleted_quota WHERE month<?", [month])?;
        Ok(())
    }
    pub fn add_used(&self, account: &Account, month: i64, bytes: u64) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO usage VALUES(?1,?2,?3) ON CONFLICT DO UPDATE SET bytes=bytes+?3",
            params![account, month, bytes as i64],
        )?;
        self.db.execute("DELETE FROM usage WHERE month<?", [month - 2])?;
        Ok(())
    }
}

/// An account may enroll its own device again, which replaces the old one. Nobody else's place can be taken.
fn add(tx: &Transaction, public: &str, label: &str, role: Role, mailbox: &str, account: Option<&Account>) -> rusqlite::Result<bool> {
    if account.is_some() {
        let theirs: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM devices WHERE mailbox=? AND revoked=0 AND account IS NOT ?)",
            params![mailbox, account],
            |r| r.get(0),
        )?;
        if theirs {
            return Ok(false);
        }
        tx.execute(
            "UPDATE devices SET revoked=1 WHERE mailbox=? AND role=? AND revoked=0",
            params![mailbox, role.name()],
        )?;
    }
    let added = tx.execute(
        "INSERT OR IGNORE INTO devices(public,label,role,mailbox,account,seen) VALUES(?,?,?,?,?,?)",
        params![public, label, role.name(), mailbox, account, now() / 86_400 * 86_400],
    )?;
    Ok(added == 1)
}

#[cfg(test)]
mod tests {
    mod retention;
    use super::*;
    use lumen_link::relay::mailbox;

    fn auth(role: Role, mailbox: &str, forget: bool) -> Auth {
        Auth::sign(&random(), &random(), role, mailbox.into(), forget)
    }
    fn sign_in(a: &Auth) -> SignIn {
        SignIn { public: a.public.clone(), role: a.role, mailbox: a.mailbox.clone() }
    }
    fn enrollment(a: &Auth, token: String) -> Enrollment {
        Enrollment { public: a.public.clone(), role: a.role, mailbox: a.mailbox.clone(), token }
    }
    fn allowed(db: &Store, a: &Auth) -> bool {
        db.device(a).unwrap().is_some()
    }

    #[test]
    fn google_identity_is_separate_and_deletion_revokes_only_its_owner() {
        let mut db = Store::open(":memory:").unwrap();
        let github = db.account(123);
        let google = db.google_account("123");
        assert_ne!(github, google);
        assert_eq!(google, db.google_account("123"));
        assert_ne!(google, db.google_account("124"));
        let g = auth(Role::Pc, &mailbox(&random()), false);
        let gh = auth(Role::Pc, &mailbox(&random()), false);
        let invite = db.sign_in_google(&sign_in(&g), &google, 1).unwrap();
        let gh_invite = db.sign_in(&sign_in(&gh), &github, 4).unwrap();
        let thief = auth(Role::Pc, &gh.mailbox, false);
        assert_eq!(db.sign_in_google(&sign_in(&thief), &google, 4), Err(SignInFailure::Denied));
        let other = auth(Role::Pc, &mailbox(&random()), false);
        assert_eq!(db.sign_in_google(&sign_in(&other), &google, 1), Err(SignInFailure::TooManyPairs));
        db.delete_associated_data(&google, crate::calendar::month(now()), 0, 1000).unwrap();
        assert!(!allowed(&db,&g));
        assert!(allowed(&db,&gh));
        let g_phone = auth(Role::Phone,&g.mailbox,false);
        assert!(!db.enroll(&enrollment(&g_phone,invite)).unwrap());
        let gh_phone = auth(Role::Phone,&gh.mailbox,false);
        assert!(db.enroll(&enrollment(&gh_phone,gh_invite)).unwrap());
        assert_eq!(db.device(&gh_phone).unwrap(),Some(Some(github)));
        let db_text: i64 = db.db.query_row("SELECT COUNT(*) FROM devices WHERE label='google'", [], |row| row.get(0)).unwrap();
        assert_eq!(db_text,0);
    }

    #[test]
    fn token_burn_expiry_binding_and_revocation() {
        let mut db = Store::open(":memory:").unwrap();
        let mut a = auth(Role::Pc, &mailbox(&random()), false);
        let mut e = enrollment(&a, db.issue("one").unwrap());
        assert!(db.enroll(&e).unwrap());
        assert!(allowed(&db, &a));
        a.role = Role::Phone;
        assert!(!allowed(&db, &a));
        let p = auth(Role::Phone, &a.mailbox, true);
        e.public = p.public.clone();
        e.role = Role::Phone;
        assert!(!db.enroll(&e).unwrap());
        e.token = db.issue("expired").unwrap();
        db.db.execute("UPDATE tokens SET expires=0", []).unwrap();
        assert!(!db.enroll(&e).unwrap());
        e.token = db.issue("phone").unwrap();
        assert!(db.enroll(&e).unwrap());
        assert!(db.forget(&p).unwrap());
        assert!(!allowed(&db, &p));
        a.role = Role::Pc;
        assert!(!allowed(&db, &a));
    }

    #[test]
    fn a_forgotten_pair_is_nobodys() {
        let mut db = Store::open(":memory:").unwrap();
        let me = db.account(1);
        let room = mailbox(&random());
        let (pc, phone) = (auth(Role::Pc, &room, false), auth(Role::Phone, &room, true));
        let code = db.sign_in(&sign_in(&pc), &me, 4).unwrap();
        assert!(db.enroll(&enrollment(&phone, code)).unwrap());
        assert!(db.record_admission(&pc, Some(me)).unwrap());
        let known = |db: &Store| -> u32 {
            db.db.query_row("SELECT COUNT(*) FROM devices WHERE account IS NOT NULL OR seen<>0", [], |row| row.get(0)).unwrap()
        };
        assert_eq!(known(&db), 2);
        assert!(db.forget(&phone).unwrap());
        assert_eq!(known(&db), 0);
        assert!(!allowed(&db, &pc) && !allowed(&db, &phone));
        assert!(db.forget(&phone).unwrap(), "a phone that did not hear the answer asks again");
    }

    #[test]
    fn one_sign_in_enrolls_both_halves_and_nothing_else() {
        let mut db = Store::open(":memory:").unwrap();
        let me = db.account(1);
        let room = mailbox(&random());
        let (pc, phone) = (auth(Role::Pc, &room, false), auth(Role::Phone, &room, false));
        let code = db.sign_in(&sign_in(&pc), &me, 4).unwrap();
        assert_eq!(db.device(&pc).unwrap(), Some(Some(me)));

        // The code is for this pair's phone only, and is gone after a wrong try.
        let elsewhere = auth(Role::Phone, &mailbox(&random()), false);
        assert!(!db.enroll(&enrollment(&elsewhere, code.clone())).unwrap());
        assert!(!db.enroll(&enrollment(&phone, code)).unwrap());

        let again = auth(Role::Pc, &room, false);
        let code = db.sign_in(&sign_in(&again), &me, 4).unwrap();
        assert!(!allowed(&db, &pc) && allowed(&db, &again), "signing in again replaces the old key");
        assert!(db.enroll(&enrollment(&phone, code)).unwrap());
        assert_eq!(db.device(&phone).unwrap(), Some(Some(me)));

        // Someone else who learns the mailbox can't take a place in it.
        let thief = auth(Role::Pc, &room, false);
        let other = db.account(2);
        assert_eq!(db.sign_in(&sign_in(&thief), &other, 4), Err(SignInFailure::Denied));
        assert!(allowed(&db, &again));
    }

    #[test]
    fn an_account_keeps_a_few_pairs_and_replaces_only_unused_ones() {
        let mut db = Store::open(":memory:").unwrap();
        let me = db.account(1);
        let pairs: Vec<Auth> = (0..3).map(|_| auth(Role::Pc, &mailbox(&random()), false)).collect();
        db.sign_in(&sign_in(&pairs[0]), &me, 2).unwrap();
        db.sign_in(&sign_in(&pairs[1]), &me, 2).unwrap();
        assert_eq!(db.sign_in(&sign_in(&pairs[2]), &me, 2), Err(SignInFailure::TooManyPairs));
        db.db.execute("UPDATE devices SET seen=1 WHERE public=?", [&pairs[0].public]).unwrap();
        db.sign_in(&sign_in(&pairs[2]), &me, 2).unwrap();
        assert!(!allowed(&db, &pairs[0]) && allowed(&db, &pairs[1]) && allowed(&db, &pairs[2]));
        db.db.execute("UPDATE devices SET seen=1", []).unwrap();
        assert!(db.record_admission(&pairs[1], Some(me)).unwrap());
        let seen: i64 = db.db.query_row("SELECT MAX(seen) FROM devices", [], |r| r.get(0)).unwrap();
        assert!(seen > 1 && seen % 86_400 == 0);
    }

    #[test]
    fn deleting_an_owner_erases_only_their_associated_data() {
        let mut db = Store::open(":memory:").unwrap();
        let mine = db.account(1);
        let theirs = db.account(2);
        let room = mailbox(&random());
        let phone = auth(Role::Phone, &room, false);
        let pc = auth(Role::Pc, &room, false);
        let invite = db.sign_in(&sign_in(&pc), &mine, 4).unwrap();
        assert!(db.enroll(&enrollment(&phone, invite)).unwrap());
        let waiting = auth(Role::Pc, &mailbox(&random()), false);
        let pending = db.sign_in(&sign_in(&waiting), &mine, 4).unwrap();
        let other = auth(Role::Pc, &mailbox(&random()), false);
        let other_invite = db.sign_in(&sign_in(&other), &theirs, 4).unwrap();
        let month = crate::calendar::month(now());
        db.add_used(&mine, month, 123).unwrap();
        db.add_used(&theirs, month, 456).unwrap();
        db.add_used(&[0; 32], month, 999).unwrap();
        assert!(db.delete_associated_data(&[0; 32], month, 0, 1000).is_err());
        db.delete_associated_data(&mine, month, 0, 1000).unwrap();
        db.delete_associated_data(&mine, month, 0, 1000).unwrap(); // idempotent retry
        for device in [&phone, &pc, &waiting] {
            assert_eq!(db.device(device).unwrap(), None);
        }
        assert!(!db.enroll(&enrollment(&auth(Role::Phone, &waiting.mailbox, false), pending)).unwrap());
        assert_eq!(db.device(&other).unwrap(), Some(Some(theirs)));
        assert!(db.enroll(&enrollment(&auth(Role::Phone, &other.mailbox, false), other_invite)).unwrap());
        assert_eq!(db.used(&mine, month).unwrap(), 0);
        assert_eq!(db.quota_used(&mine, month).unwrap(), 123);
        assert_eq!(db.quota_used(&theirs, month).unwrap(), 456);
        assert_eq!(db.quota_used(&mine, month + 1).unwrap(), 0);
        assert_eq!(db.used(&theirs, month).unwrap(), 456);
        assert_eq!(db.used(&[0; 32], month).unwrap(), 999);
    }

    #[test]
    fn deletion_rolls_back_if_any_table_cannot_be_erased() {
        let mut db = Store::open(":memory:").unwrap();
        let owner = db.account(1);
        let pc = auth(Role::Pc, &mailbox(&random()), false);
        let pending = db.sign_in(&sign_in(&pc), &owner, 4).unwrap();
        let month = crate::calendar::month(now());
        db.add_used(&owner, month, 123).unwrap();
        db.db.execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON usage
            BEGIN SELECT RAISE(ABORT, 'test failure'); END;").unwrap();
        assert!(db.delete_associated_data(&owner, month, 17, 1000).is_err());
        assert_eq!(db.device(&pc).unwrap(), Some(Some(owner)));
        assert_eq!(db.used(&owner, month).unwrap(), 123);
        let kept: i64 = db.db.query_row("SELECT COUNT(*) FROM deleted_quota", [], |row| row.get(0)).unwrap();
        assert_eq!(kept, 0, "quota move also rolls back");
        let phone = auth(Role::Phone, &pc.mailbox, false);
        assert!(db.enroll(&enrollment(&phone, pending)).unwrap());
    }

    #[test]
    fn deletion_retains_one_month_marker_without_linked_account_history() {
        let mut db = Store::open(":memory:").unwrap();
        let owner = db.account(1);
        let other = db.account(2);
        let month = crate::calendar::month(now());
        db.add_used(&owner, month - 2, 45).unwrap();
        db.add_used(&owner, month - 1, 25).unwrap();
        db.add_used(&owner, month, 20).unwrap();
        db.add_used(&other, month, 77).unwrap();
        db.delete_associated_data(&owner, month, 10, 100).unwrap();
        let row: (i64, [u8; 32], i64) = db.db.query_row("SELECT month,quota,bytes FROM deleted_quota", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
        assert_eq!(row.0, month);
        assert_eq!(row.1, db.quota_key(&owner, month));
        assert_ne!(row.1, owner);
        assert_ne!(row.1, db.quota_key(&other, month));
        assert_ne!(row.1, db.quota_key(&owner, month + 1));
        assert_eq!(row.2, 30);
        for past in [month - 2, month - 1, month] { assert_eq!(db.used(&owner, past).unwrap(), 0); }
        assert_eq!(db.quota_used(&other, month).unwrap(), 77);
        db.purge_quota(month + 1).unwrap();
        let count: i64 = db.db.query_row("SELECT COUNT(*) FROM deleted_quota", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn failed_deletion_preserves_live_meter_and_pending_accounting() {
        let mut db = Store::open(":memory:").unwrap();
        let owner = db.account(1);
        let now = now();
        let month = crate::calendar::month(now);
        let usage = crate::budget::Usage::open(&db, 1000, 10000, now).unwrap();
        let meter = usage.account(&db, &owner, now).unwrap();
        meter.add(20);
        usage.save(&db, now).unwrap();
        meter.add(15);
        db.db.execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON usage BEGIN SELECT RAISE(ABORT,'test failure'); END;").unwrap();
        assert!(usage.delete_account(&mut db, &owner, now).is_err());
        assert!(meter.active());
        assert_eq!(meter.used(), 35);
        assert_eq!(db.quota_used(&owner, month).unwrap(), 20);
        db.db.execute_batch("DROP TRIGGER fail_delete").unwrap();
        meter.add(5);
        usage.delete_account(&mut db, &owner, now).unwrap();
        assert!(!meter.active());
        assert_eq!(db.used(&owner, month).unwrap(), 0);
        assert_eq!(db.quota_used(&owner, month).unwrap(), 40);
    }

    #[test]
    fn deletion_does_not_remove_other_code_or_security_block() {
        let mut db = Store::open(":memory:").unwrap();
        let owner = db.account(1);
        let pc = auth(Role::Pc, &mailbox(&random()), false);
        db.sign_in(&sign_in(&pc), &owner, 4).unwrap();
        assert!(db.block(1).unwrap());
        let operator_code = db.issue("operator").unwrap();
        db.delete_associated_data(&owner, crate::calendar::month(now()), 0, 1000).unwrap();
        assert_eq!(db.sign_in(&sign_in(&auth(Role::Pc, &pc.mailbox, false)), &owner, 4), Err(SignInFailure::Blocked));
        let unrelated = auth(Role::Pc, &mailbox(&random()), false);
        assert!(db.enroll(&enrollment(&unrelated, operator_code)).unwrap());
        assert_eq!(db.device(&unrelated).unwrap(), Some(None));
    }

    #[test]
    fn a_blocked_account_is_out_for_good() {
        let mut db = Store::open(":memory:").unwrap();
        let me = db.account(1);
        let pc = auth(Role::Pc, &mailbox(&random()), false);
        let code = db.sign_in(&sign_in(&pc), &me, 4).unwrap();
        assert!(db.block(1).unwrap());
        assert!(!allowed(&db, &pc));
        assert!(!db.enroll(&enrollment(&auth(Role::Phone, &pc.mailbox, false), code)).unwrap());
        assert_eq!(db.sign_in(&sign_in(&auth(Role::Pc, &pc.mailbox, false)), &me, 4), Err(SignInFailure::Blocked));
        assert!(!db.block(99).unwrap());
    }

    #[test]
    fn an_older_database_is_brought_up_to_date_once() {
        let dir = std::env::temp_dir().join(format!("lumen-db-{}", lumen_link::to_hex(&random())));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("state.db");
        let room = mailbox(&random());
        let old = auth(Role::Pc, &room, false);
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("CREATE TABLE tokens(hash BLOB PRIMARY KEY,label TEXT NOT NULL,expires INTEGER NOT NULL);
                CREATE TABLE devices(id INTEGER PRIMARY KEY AUTOINCREMENT,public TEXT UNIQUE NOT NULL,
                label TEXT NOT NULL,role TEXT NOT NULL,mailbox TEXT NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);").unwrap();
            db.execute("INSERT INTO devices(public,label,role,mailbox) VALUES(?,'old','pc',?)", [&old.public, &room]).unwrap();
        }
        let first = Store::open(path.to_str().unwrap()).unwrap();
        assert_eq!(first.device(&old).unwrap(), Some(None));
        let second = Store::open(path.to_str().unwrap()).unwrap();
        assert_eq!(first.account(5), second.account(5));
        assert_ne!(first.account(5), first.account(6));
        // The running relay notices what the command line changes.
        let before = first.version().unwrap();
        assert_eq!(second.revoke(1).unwrap(), 1);
        assert_ne!(first.version().unwrap(), before);
        assert_eq!(first.device(&old).unwrap(), None);
        drop((first, second));
        fs::remove_dir_all(&dir).unwrap();
    }
}
