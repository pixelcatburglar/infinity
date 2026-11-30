//! Durable scheduler payloads shared by persistence and job producers.
//! Deadlines use FILETIME and payloads retain their original JSON text. This plain
//! record has no client counterpart; handler execution and wakeups remain upper.

#[derive(Clone, Debug)]
pub struct Job { pub id: String, pub kind: String, pub due_at: i64, pub payload: String }
