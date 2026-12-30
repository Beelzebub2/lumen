"""Owner-private local SQLite storage for durable operation fences.

The prototype verifies POSIX permissions only. Windows ACL and local-volume
qualification are separate production gates. A hostile process with the same
owner's privileges is outside this filesystem boundary.
"""

from __future__ import annotations

import os
import re
import sqlite3
import stat
from contextlib import contextmanager
from pathlib import Path

from .contract import require
from .json_contract import ContractError

DB_NAME = "store-fence.sqlite3"
SCHEMA_VERSION = 2
_V1_SCHEMA = (
    """CREATE TABLE approvals (
        kind TEXT NOT NULL CHECK(kind IN ('draft','certify')),
        fingerprint TEXT NOT NULL,
        app_id TEXT NOT NULL,
        expires INTEGER NOT NULL,
        mode TEXT,
        binding TEXT NOT NULL,
        consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1)),
        PRIMARY KEY(kind,fingerprint)
    )""",
    """CREATE TABLE products (
        app_id TEXT PRIMARY KEY,
        plan_fingerprint TEXT NOT NULL UNIQUE,
        phase TEXT NOT NULL CHECK(phase IN ('draft_claimed','draft_ready','certification_claimed')),
        receipt_fingerprint TEXT UNIQUE
    )""",
    """CREATE TABLE receipts (
        fingerprint TEXT PRIMARY KEY,
        app_id TEXT NOT NULL,
        plan_fingerprint TEXT NOT NULL,
        expires INTEGER NOT NULL,
        mode TEXT NOT NULL,
        binding TEXT NOT NULL
    )""",
)
_V1_TABLES = frozenset({"approvals", "products", "receipts"})
_SCHEMA = _V1_SCHEMA + (
    """CREATE TABLE reconciliations (
        plan_fingerprint TEXT PRIMARY KEY,
        receipt_fingerprint TEXT NOT NULL UNIQUE,
        app_id TEXT NOT NULL,
        published_id TEXT NOT NULL,
        baseline TEXT NOT NULL,
        version TEXT NOT NULL,
        binding TEXT NOT NULL,
        decision TEXT NOT NULL UNIQUE,
        expires INTEGER NOT NULL,
        observed INTEGER NOT NULL
    )""",
)
_TABLES = _V1_TABLES | {"reconciliations"}


def private_directory(path: Path):
    require(os.name == "posix" and hasattr(os, "O_NOFOLLOW"), "private filesystem qualification unavailable")
    require(path.is_absolute() and ".." not in path.parts, "private directory must be absolute")
    try:
        info = path.lstat()
        resolved = path.resolve(strict=True)
    except OSError:
        raise ContractError("private directory unavailable") from None
    require(resolved == path and stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
            and stat.S_IMODE(info.st_mode) == 0o700, "directory is not owner-private")
    # A writable non-sticky ancestor would let another account swap the private
    # directory name. Permit root/owner-managed ancestors and sticky shared tmp.
    for parent in path.parents:
        try:
            ancestor = parent.lstat()
        except OSError:
            raise ContractError("private directory parent unavailable") from None
        require(stat.S_ISDIR(ancestor.st_mode) and ancestor.st_uid in (0, os.getuid()) and
                (not ancestor.st_mode & 0o022 or ancestor.st_mode & stat.S_ISVTX),
                "private directory has an untrusted parent")
    return (info.st_dev, info.st_ino)


def private_file(path: Path):
    try:
        info = path.lstat()
    except OSError:
        raise ContractError("private database file unavailable") from None
    require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and info.st_nlink == 1 and stat.S_IMODE(info.st_mode) == 0o600,
            "database file is not owner-private")
    return (info.st_dev, info.st_ino)


class PrivateDb:
    def __init__(self, directory: Path, *, initialize=False, migrate_v1=False):
        self._directory = Path(directory)
        self._directory_id = private_directory(self._directory)
        self._path = self._directory / DB_NAME
        require(type(initialize) is bool and type(migrate_v1) is bool and not (initialize and migrate_v1),
                "invalid database initialization or migration request")
        # Never silently create a replacement ledger during resume. Explicit
        # first-time initialization is a separate trusted operator action.
        if initialize:
            try:
                descriptor = os.open(self._path, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
            except OSError:
                raise ContractError("private database already exists or could not be initialized") from None
            else:
                os.close(descriptor)
        self._file_id = private_file(self._path)
        with self.transaction(initializing=initialize or migrate_v1) as db:
            if initialize:
                require(db.execute("PRAGMA user_version").fetchone()[0] == 0 and not self._tables(db),
                        "unknown database schema")
                for statement in _SCHEMA:
                    db.execute(statement)
                db.execute(f"PRAGMA user_version={SCHEMA_VERSION}")
            elif migrate_v1:
                # Explicit offline migration of the exact old schema only.
                # Existing tables and every old claim/receipt remain intact.
                require(db.execute("PRAGMA user_version").fetchone()[0] == 1
                        and self._tables(db) == _V1_TABLES and self._schema_matches(db, _V1_SCHEMA),
                        "unknown or already migrated database schema")
                db.execute(_SCHEMA[-1])
                db.execute(f"PRAGMA user_version={SCHEMA_VERSION}")

    def _tables(self, db):
        rows = db.execute("SELECT type,name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'").fetchall()
        require(all(row[0] == "table" for row in rows), "unexpected database objects")
        return frozenset(row[1] for row in rows)

    @staticmethod
    def _schema_matches(db, schema=_SCHEMA):
        normalized = lambda sql: re.sub(r"\s+", " ", sql.strip())
        rows = db.execute("SELECT sql FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'").fetchall()
        return {normalized(row[0]) for row in rows} == {normalized(sql) for sql in schema}

    def _check_paths(self):
        require(private_directory(self._directory) == self._directory_id and private_file(self._path) == self._file_id,
                "private database identity changed")
        # A previous interrupted rollback journal must also remain private;
        # never remove or replace it. SQLite recovers it transactionally.
        for suffix in ("-journal", "-wal", "-shm"):
            candidate = Path(str(self._path) + suffix)
            if candidate.exists() or candidate.is_symlink():
                private_file(candidate)
                require(suffix == "-journal", "unexpected SQLite journal mode")

    @contextmanager
    def transaction(self, *, initializing=False):
        self._check_paths()
        connection = None
        try:
            # mode=rw refuses implicit DB creation after path verification.
            connection = sqlite3.connect(self._path.as_uri() + "?mode=rw", uri=True,
                                         timeout=5.0, isolation_level=None)
            connection.row_factory = sqlite3.Row
            connection.execute("PRAGMA trusted_schema=OFF")
            connection.execute("PRAGMA foreign_keys=ON")
            connection.execute("PRAGMA synchronous=FULL")
            require(connection.execute("PRAGMA journal_mode").fetchone()[0] == "delete",
                    "unexpected SQLite journal mode")
            connection.execute("BEGIN IMMEDIATE")
            self._check_paths()
            if not initializing:
                require(connection.execute("PRAGMA user_version").fetchone()[0] == SCHEMA_VERSION
                        and self._tables(connection) == _TABLES and self._schema_matches(connection), "unknown database schema")
            yield connection
            connection.execute("COMMIT")
        except ContractError:
            if connection is not None and connection.in_transaction:
                try:
                    connection.execute("ROLLBACK")
                except sqlite3.Error:
                    raise ContractError("private operation store rollback uncertain") from None
            raise
        except (sqlite3.Error, OSError):
            if connection is not None and connection.in_transaction:
                try:
                    connection.execute("ROLLBACK")
                except sqlite3.Error:
                    pass
            raise ContractError("private operation store unavailable or outcome uncertain") from None
        finally:
            if connection is not None:
                try:
                    connection.close()
                except sqlite3.Error:
                    pass
