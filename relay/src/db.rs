use lumen_link::relay::{now, Auth, Enrollment};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub struct Store(Connection);
impl Store {
    pub fn open(path: &str) -> rusqlite::Result<Self> {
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
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS tokens(hash BLOB PRIMARY KEY,label TEXT NOT NULL,expires INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS devices(id INTEGER PRIMARY KEY AUTOINCREMENT,public TEXT UNIQUE NOT NULL,
                label TEXT NOT NULL,role TEXT NOT NULL,mailbox TEXT NOT NULL,revoked INTEGER NOT NULL DEFAULT 0);
            CREATE UNIQUE INDEX IF NOT EXISTS binding ON devices(mailbox,role) WHERE revoked=0;")?;
        Ok(Self(db))
    }
    pub fn issue(&self, label: &str) -> rusqlite::Result<String> {
        let token = lumen_link::to_hex(&lumen_link::relay::random());
        self.0
            .execute("DELETE FROM tokens WHERE expires<=?1", [now()])?;
        self.0.execute(
            "INSERT INTO tokens VALUES(?,?,?)",
            params![
                Sha256::digest(token.as_bytes()).as_slice(),
                label,
                now() + 600
            ],
        )?;
        Ok(token)
    }
    pub fn enroll(&mut self, req: &Enrollment) -> rusqlite::Result<bool> {
        if !req.valid() {
            return Ok(false);
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let label: Option<String> = tx
            .query_row(
                "DELETE FROM tokens WHERE hash=? AND expires>? RETURNING label",
                params![Sha256::digest(req.token.as_bytes()).as_slice(), now()],
                |r| r.get(0),
            )
            .optional()?;
        let Some(label) = label else { return Ok(false) };
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO devices(public,label,role,mailbox) VALUES(?,?,?,?)",
            params![req.public, label, req.role.name(), req.mailbox],
        )?;
        tx.commit()?;
        Ok(inserted == 1)
    }
    pub fn allowed(&self, a: &Auth) -> bool {
        self.0
            .query_row(
                "SELECT 1 FROM devices WHERE public=? AND role=? AND mailbox=? AND revoked=0",
                params![a.public, a.role.name(), a.mailbox],
                |_| Ok(()),
            )
            .is_ok()
    }
    pub fn forget(&mut self, a: &Auth) -> rusqlite::Result<bool> {
        if a.role != lumen_link::relay::Role::Phone || !a.forget {
            return Ok(false);
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
            tx.execute("UPDATE devices SET revoked=1 WHERE mailbox=?", [&a.mailbox])?;
        }
        tx.commit()?;
        Ok(true)
    }
    pub fn revoke(&self, id: i64) -> rusqlite::Result<usize> {
        self.0.execute(
            "UPDATE devices SET revoked=1 WHERE id=? AND revoked=0",
            [id],
        )
    }
    pub fn list(&self) -> rusqlite::Result<()> {
        let mut query = self
            .0
            .prepare("SELECT id,role,label,revoked FROM devices ORDER BY id")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            println!(
                "{} {} {} {}",
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                if row.get::<_, bool>(3)? {
                    "revoked"
                } else {
                    "active"
                },
                row.get::<_, String>(2)?
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_link::relay::{mailbox, random, Role};
    #[test]
    fn token_burn_expiry_binding_and_revocation() {
        let mut db = Store::open(":memory:").unwrap();
        let mut a = Auth::sign(&random(), &random(), Role::Pc, mailbox(&random()), false);
        let mut e = Enrollment {
            public: a.public.clone(),
            role: a.role,
            mailbox: a.mailbox.clone(),
            token: db.issue("one").unwrap(),
        };
        assert!(db.enroll(&e).unwrap());
        assert!(db.allowed(&a));
        a.role = Role::Phone;
        assert!(!db.allowed(&a));
        let p = Auth::sign(&random(), &random(), Role::Phone, a.mailbox.clone(), true);
        e.public = p.public.clone();
        e.role = Role::Phone;
        assert!(!db.enroll(&e).unwrap());
        e.token = db.issue("expired").unwrap();
        db.0.execute("UPDATE tokens SET expires=0", []).unwrap();
        assert!(!db.enroll(&e).unwrap());
        e.token = db.issue("phone").unwrap();
        assert!(db.enroll(&e).unwrap());
        assert!(db.forget(&p).unwrap());
        assert!(!db.allowed(&p));
        a.role = Role::Pc;
        assert!(!db.allowed(&a));
    }
}
