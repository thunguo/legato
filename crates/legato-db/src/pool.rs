use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OpenFlags};

use crate::error::{DbError, DbResult};
use crate::migrations::initialize_schema;
use crate::tx::tx_immediate;

const READ_POOL_SIZE: usize = 4;

#[derive(Debug)]
struct ReadPool {
    conns: Vec<Mutex<Connection>>,
    cursor: AtomicUsize,
}

impl ReadPool {
    fn open(path: &Path, size: usize) -> DbResult<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut conns = Vec::with_capacity(size);
        for _ in 0..size {
            let conn = Connection::open_with_flags(path, flags)?;
            conn.pragma_update(None, "query_only", "ON")?;
            conn.pragma_update(None, "busy_timeout", 5000)?;
            conns.push(Mutex::new(conn));
        }
        Ok(Self {
            conns,
            cursor: AtomicUsize::new(0),
        })
    }

    fn with_conn<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Connection) -> DbResult<T>,
    {
        let start = self.cursor.fetch_add(1, Ordering::Relaxed) % self.conns.len();
        // Prefer an uncontended reader slot before blocking on a busy slot.
        for offset in 0..self.conns.len() {
            let idx = (start + offset) % self.conns.len();
            if let Ok(guard) = self.conns[idx].try_lock() {
                return f(&guard);
            }
        }
        let guard = self.conns[start]
            .lock()
            .map_err(|_| DbError::LockPoisoned)?;
        f(&guard)
    }
}

/// Thread-safe handle to the Legato v2 SQLite database (WAL + FTS5) with
/// serialized writes and a concurrent read-only WAL connection pool.
#[derive(Debug, Clone)]
pub struct Store {
    write_conn: Arc<Mutex<Connection>>,
    read_pool: Option<Arc<ReadPool>>,
}

impl Store {
    /// Open or create a persistent SQLite database at `path` in WAL mode with
    /// a dedicated write connection and a concurrent read-only connection pool.
    pub fn open(path: impl AsRef<Path>) -> DbResult<Self> {
        let path = path.as_ref();
        let conn = Connection::open(path)?;
        initialize_schema(&conn)?;
        let read_pool = ReadPool::open(path, READ_POOL_SIZE)?;
        Ok(Self {
            write_conn: Arc::new(Mutex::new(conn)),
            read_pool: Some(Arc::new(read_pool)),
        })
    }

    /// Open an isolated in-memory SQLite database (for fast unit tests).
    pub fn open_in_memory() -> DbResult<Self> {
        let conn = Connection::open_in_memory()?;
        initialize_schema(&conn)?;
        Ok(Self {
            write_conn: Arc::new(Mutex::new(conn)),
            read_pool: None,
        })
    }

    /// Number of dedicated read-only WAL connections backing this handle (`0` for in-memory DBs).
    #[must_use]
    pub fn read_pool_size(&self) -> usize {
        self.read_pool.as_ref().map_or(0, |p| p.conns.len())
    }

    pub(crate) fn with_write<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Connection) -> DbResult<T>,
    {
        let guard = self.write_conn.lock().map_err(|_| DbError::LockPoisoned)?;
        f(&guard)
    }

    pub(crate) fn with_read<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Connection) -> DbResult<T>,
    {
        if let Some(pool) = &self.read_pool {
            pool.with_conn(f)
        } else {
            let guard = self.write_conn.lock().map_err(|_| DbError::LockPoisoned)?;
            f(&guard)
        }
    }

    /// Execute a closure inside an `IMMEDIATE` SQLite write transaction with automatic rollback on error.
    pub(crate) fn with_write_tx<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Connection) -> DbResult<T>,
    {
        self.with_write(|conn| tx_immediate(conn, f))
    }

    /// Execute a read operation off the Tokio async worker thread using the WAL read pool.
    pub async fn run_read<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Store) -> DbResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(&store))
            .await
            .map_err(|err| DbError::Join(err.to_string()))?
    }

    /// Execute a write operation off the Tokio async worker thread using the serialized writer.
    pub async fn run_write<F, T>(&self, f: F) -> DbResult<T>
    where
        F: FnOnce(&Store) -> DbResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let store = self.clone();
        tokio::task::spawn_blocking(move || f(&store))
            .await
            .map_err(|err| DbError::Join(err.to_string()))?
    }
}
