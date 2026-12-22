//! What a tool prints: read as it comes, kept within a size limit and searched for complaints.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// The longest line that is searched for complaints.
const LINE_LIMIT: usize = 1 << 20;
/// The most complaints of one kind that are kept. The log has the rest.
const NOTICE_LIMIT: usize = 100;
/// The most characters of a line that a refusal shows.
const SHOWN: usize = 300;

/// What a line of a tool's log says about the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Notice {
    Nothing,
    /// The person who uses the result should see it.
    Warning,
    /// The result cannot be used.
    Problem,
}

pub(crate) type Classify = fn(&str) -> Notice;

/// Everything a tool printed on its two output streams, in the order it arrived.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Log {
    /// The output. A marker line stands where the middle was left out to keep to the size limit.
    pub(crate) text: String,
    pub(crate) omitted: u64,
    /// Lines from the whole output, those of the part left out included.
    pub(crate) problems: Vec<String>,
    pub(crate) warnings: Vec<String>,
}

/// Collects output that arrives in pieces of any size.
struct Capture {
    head_limit: usize,
    tail_limit: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    omitted: u64,
    classify: Classify,
    line: Vec<u8>,
    line_too_long: bool,
    problems: Vec<String>,
    warnings: Vec<String>,
}

impl Capture {
    fn new(limit: usize, classify: Classify) -> Self {
        Self {
            head_limit: limit - limit / 2,
            tail_limit: limit / 2,
            head: Vec::new(),
            tail: VecDeque::new(),
            omitted: 0,
            classify,
            line: Vec::new(),
            line_too_long: false,
            problems: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        let (head, tail) = bytes.split_at(bytes.len().min(self.head_limit - self.head.len()));
        self.head.extend_from_slice(head);
        self.tail.extend(tail);
        let excess = self.tail.len().saturating_sub(self.tail_limit);
        self.tail.drain(..excess);
        self.omitted += excess as u64;

        // A carriage return ends a line too: tools print a progress line over and over with it.
        for piece in bytes.split_inclusive(|byte| matches!(byte, b'\n' | b'\r')) {
            let (text, ended) = match piece.split_last() {
                Some((b'\n' | b'\r', text)) => (text, true),
                _ => (piece, false),
            };
            let room = LINE_LIMIT - self.line.len();
            self.line_too_long |= text.len() > room;
            self.line.extend_from_slice(&text[..text.len().min(room)]);
            if ended {
                self.end_line();
            }
        }
    }

    fn end_line(&mut self) {
        if std::mem::take(&mut self.line_too_long) {
            add(&mut self.problems, &format!("a line of output has more than {LINE_LIMIT} bytes and was not checked for errors"));
        } else if !self.line.is_empty() {
            let line = String::from_utf8_lossy(&self.line);
            match (self.classify)(&line) {
                Notice::Nothing => {}
                Notice::Warning => add(&mut self.warnings, &line),
                Notice::Problem => add(&mut self.problems, &line),
            }
        }
        self.line.clear();
    }

    /// The log so far. An unfinished last line counts as a line.
    fn log(&mut self) -> Log {
        self.end_line();
        let mut text = String::from_utf8_lossy(&self.head).into_owned();
        if self.omitted > 0 {
            text.push_str(&format!("\n[SiliconCraft left out {} bytes of output here]\n", self.omitted));
        }
        text.push_str(&String::from_utf8_lossy(self.tail.make_contiguous()));
        Log { text, omitted: self.omitted, problems: self.problems.clone(), warnings: self.warnings.clone() }
    }
}

fn add(lines: &mut Vec<String>, line: &str) {
    match lines.len() {
        NOTICE_LIMIT => lines.push("(the log has more lines like these)".to_owned()),
        len if len < NOTICE_LIMIT => lines.push(shown(line)),
        _ => {}
    }
}

/// A line of a log as a refusal shows it: short, and without control characters, which a terminal
/// would obey.
pub(crate) fn shown(line: &str) -> String {
    let line = line.replace(char::is_control, " ");
    let line = line.trim();
    match line.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line.to_owned(),
    }
}

/// A word from an input as a refusal quotes it: in quotes, and short.
pub(crate) fn quoted(word: &str) -> String {
    format!("{:?}", shown(word))
}

/// A thread that empties a tool's output pipe, so that the tool never waits for a reader. It ends with
/// the output, or with the first output after this is dropped.
pub(crate) struct Reader {
    capture: Arc<Mutex<Capture>>,
    /// Nothing is sent. The sender is dropped when the thread ends.
    done: Receiver<()>,
}

impl Reader {
    pub(crate) fn start(mut source: impl Read + Send + 'static, limit: usize, classify: Classify) -> io::Result<Self> {
        let capture = Arc::new(Mutex::new(Capture::new(limit, classify)));
        let (sender, done) = mpsc::channel();
        let shared = Arc::downgrade(&capture);
        thread::Builder::new().name("tool output".to_owned()).spawn(move || {
            let _until_the_end = sender;
            let mut buffer = vec![0; 64 * 1024];
            loop {
                let read = source.read(&mut buffer);
                // The run is over, but a process that it left behind goes on printing.
                let Some(capture) = shared.upgrade() else { break };
                match read {
                    Ok(0) => break,
                    Ok(count) => lock(&capture).push(&buffer[..count]),
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(error) => {
                        add(&mut lock(&capture).problems, &format!("the rest of the output could not be read: {error}"));
                        break;
                    }
                }
            }
        })?;
        Ok(Self { capture, done })
    }

    /// Whether every process that could write to the pipe has closed it, waiting for that a while.
    pub(crate) fn wait(&self, limit: Duration) -> bool {
        self.done.recv_timeout(limit) != Err(RecvTimeoutError::Timeout)
    }

    /// What has arrived. The thread is not waited for: a process that keeps the pipe open would
    /// hold up the caller.
    pub(crate) fn log(&self) -> Log {
        lock(&self.capture).log()
    }
}

fn lock(capture: &Mutex<Capture>) -> MutexGuard<'_, Capture> {
    capture.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn classify(line: &str) -> Notice {
        match line {
            _ if line.contains("bad") => Notice::Problem,
            _ if line.contains("odd") => Notice::Warning,
            _ => Notice::Nothing,
        }
    }

    fn capture(limit: usize, pieces: &[&[u8]]) -> Log {
        let mut capture = Capture::new(limit, classify);
        for piece in pieces {
            capture.push(piece);
        }
        capture.log()
    }

    #[test]
    fn a_short_log_is_kept_whole() {
        let log = capture(100, &[b"one\ntw", b"o odd\r\n", b"bad end"]);
        assert_eq!(log.text, "one\ntwo odd\r\nbad end");
        assert_eq!((log.omitted, &log.problems[..], &log.warnings[..]), (0, &["bad end".to_owned()][..], &["two odd".to_owned()][..]));
        assert_eq!(capture(0, &[]), Log::default());
    }

    #[test]
    fn a_long_log_keeps_both_ends_and_still_finds_what_the_middle_says() {
        let log = capture(8, &[b"abcdef\n", b"bad news\n", b"uvwxyz"]);
        assert_eq!(log.text, "abcd\n[SiliconCraft left out 14 bytes of output here]\nwxyz");
        assert_eq!((log.omitted, log.problems), (14, vec!["bad news".to_owned()]));
        assert_eq!(capture(0, &[b"abc"]).text, "\n[SiliconCraft left out 3 bytes of output here]\n");
    }

    #[test]
    fn a_progress_line_is_not_one_long_line_but_a_long_line_is_a_problem() {
        let progress = b" Reference value :  1.0e-09\r".repeat(LINE_LIMIT / 10);
        assert_eq!(capture(10, &[&progress]).problems, [] as [&str; 0]);
        for pieces in [vec![b'x'; LINE_LIMIT + 1], [vec![b'x'; LINE_LIMIT + 1], b"\nbad".to_vec()].concat()] {
            let log = capture(10, &[&pieces]);
            assert!(log.problems[0].contains("not checked for errors"), "{:?}", log.problems);
        }
        assert_eq!(capture(10, &[&vec![b'x'; LINE_LIMIT]]).problems, [] as [&str; 0]);
    }

    #[test]
    fn repeated_complaints_are_counted_out() {
        let log = capture(10, &[&b"odd\n".repeat(NOTICE_LIMIT + 5)]);
        assert_eq!(log.warnings.len(), NOTICE_LIMIT + 1);
        assert_eq!(log.warnings[NOTICE_LIMIT], "(the log has more lines like these)");
    }

    #[test]
    fn shown_lines_are_short_and_cannot_control_a_terminal() {
        assert_eq!(shown("  Error:\t\u{1b}[31mred\u{7}  "), "Error:  [31mred");
        assert_eq!(shown(&"é".repeat(SHOWN + 1)), format!("{}...", "é".repeat(SHOWN)));
        assert_eq!(shown(&"é".repeat(SHOWN)), "é".repeat(SHOWN));
    }

    /// A process that outlives its run can hold the pipe open and go on printing.
    #[test]
    fn nobody_reads_on_when_the_run_is_over() {
        struct Endless(mpsc::Sender<()>);
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.0.send(()).map_err(|_| io::Error::other("the test is over"))?;
                thread::sleep(Duration::from_millis(1));
                buffer.fill(b'x');
                Ok(buffer.len())
            }
        }
        let (sender, reads) = mpsc::channel();
        let reader = Reader::start(Endless(sender), 100, classify).expect("a thread");
        assert!(!reader.wait(Duration::from_millis(20)));
        drop(reader);
        // The sender goes away with the pipe.
        let ended = (0..10_000).any(|_| reads.recv_timeout(Duration::from_secs(10)) == Err(RecvTimeoutError::Disconnected));
        assert!(ended, "the pipe is still read");
    }

    #[test]
    fn a_failed_read_is_a_problem() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("the cable is out"))
            }
        }
        let reader = Reader::start(b"fine\n".chain(Broken), 100, classify).expect("a thread");
        assert!(reader.wait(Duration::from_secs(10)));
        assert!(reader.wait(Duration::ZERO), "waiting again is allowed");
        let log = reader.log();
        assert_eq!(log.text, "fine\n");
        assert!(log.problems[0].contains("the cable is out"));
    }

    proptest! {
        /// The pieces that the output arrives in do not matter, and nothing goes missing unsaid.
        #[test]
        fn captures_like_a_buffer_of_everything(text in "(bad|odd|[ab\n\r]){0,40}", limit in 0_usize..30, cuts in prop::collection::vec(0_usize..8, 0..40)) {
            let mut rest = text.as_bytes();
            let mut pieces = Vec::new();
            for cut in cuts {
                let (piece, tail) = rest.split_at(cut.min(rest.len()));
                pieces.push(piece);
                rest = tail;
            }
            pieces.push(rest);
            let log = capture(limit, &pieces);

            let expected = if text.len() <= limit {
                text.clone()
            } else {
                let (head, tail) = (&text[..limit.div_ceil(2)], &text[text.len() - limit / 2..]);
                format!("{head}\n[SiliconCraft left out {} bytes of output here]\n{tail}", text.len() - limit)
            };
            prop_assert_eq!(log.text, expected);
            let lines = |wanted| text.split(['\n', '\r']).filter(|line| classify(line) == wanted).map(str::to_owned).collect::<Vec<_>>();
            prop_assert_eq!(log.problems, lines(Notice::Problem));
            prop_assert_eq!(log.warnings, lines(Notice::Warning));
        }
    }
}
