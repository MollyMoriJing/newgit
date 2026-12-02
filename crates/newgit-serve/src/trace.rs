//! `NEWGIT_TRACE=1` on the server: what a request spent its time on, as
//! the client's `NEWGIT_TRACE` says what each call to the remote took. One
//! JSON line on stderr per step, `{"trace": "<what>.<step>", "ms": …}`, so a
//! slow landing can be broken down without a profiler. Off, a step costs
//! one load of a flag.

use std::sync::OnceLock;
use std::time::Instant;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("NEWGIT_TRACE").is_some_and(|value| !value.is_empty() && value != "0")
    })
}

/// Steps of one piece of work, each timed from the one before: `mark` names
/// the step that just ended, and dropping it names what is left `<what>.rest` and the whole `<what>.total`.
pub struct Steps {
    started: Option<(String, Instant, Instant)>,
}

pub fn steps(what: &str) -> Steps {
    Steps {
        started: on().then(|| (what.to_owned(), Instant::now(), Instant::now())),
    }
}

impl Steps {
    pub fn mark(&mut self, step: &str) {
        if let Some((what, _, last)) = &mut self.started {
            let now = Instant::now();
            emit(what, step, now - *last);
            *last = now;
        }
    }
}

impl Drop for Steps {
    fn drop(&mut self) {
        if let Some((what, first, last)) = &self.started {
            let now = Instant::now();
            emit(what, "rest", now - *last);
            emit(what, "total", now - *first);
        }
    }
}

fn emit(what: &str, step: &str, took: std::time::Duration) {
    eprintln!(
        "{}",
        serde_json::json!({
            "trace": format!("{what}.{step}"),
            "ms": (took.as_secs_f64() * 10_000.0).round() / 10.0,
            "thread": format!("{:?}", std::thread::current().id()),
            "at": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |since| since.as_secs_f64()),
        })
    );
}
