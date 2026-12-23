//! A program that behaves as a test tells it to, in place of ngspice or KLayout.
//!
//! The test puts a script next to it, `<name>.run` for a run and `<name>.version` for a call that
//! asks for the version. Each line is a verb and its argument. Every verb ends by itself, so that a
//! runner that fails to end this program leaves nothing behind for long.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, exit};
use std::time::Duration;
use std::{env, thread};

/// How long a program that hangs does so.
const HANG: Duration = Duration::from_secs(120);
const BEAT: Duration = Duration::from_millis(20);

fn main() -> Result<(), Box<dyn Error>> {
    let program = env::current_exe()?;
    let arguments: Vec<String> = env::args().skip(1).collect();
    if let [verb, file] = &arguments[..]
        && verb == "heartbeat"
    {
        return heartbeat(Path::new(file));
    }
    let asks_version = matches!(&arguments[..], [option] if option == "--version" || option == "-v");
    let script = fs::read_to_string(program.with_extension(if asks_version { "version" } else { "run" }))?;
    let beside = |name: &str| program.with_file_name(name);
    for line in script.lines() {
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        match verb {
            "say" => println!("{rest}"),
            "complain" => eprintln!("{rest}"),
            // This many bytes, in lines.
            "flood" => {
                let line = [&b"x".repeat(99)[..], b"\n"].concat();
                let mut out = io::stdout().lock();
                for _ in 0..rest.parse::<usize>()? / line.len() {
                    out.write_all(&line)?;
                }
            }
            "hang" => thread::sleep(HANG),
            "pause" => thread::sleep(Duration::from_millis(rest.parse()?)),
            // Take this many bytes of memory and keep them.
            "fill" => std::mem::forget(std::hint::black_box(vec![1_u8; rest.parse()?])),
            // A process that shares the output of this one and outlives it.
            "spawn" => drop(Command::new(&program).args(["heartbeat", rest]).spawn()?),
            // Copy a file from beside the program into the current directory.
            "copy" => {
                fs::copy(beside(rest), rest)?;
            }
            "write" => fs::write(rest, "from the tool")?,
            "folder" => fs::create_dir(rest)?,
            // Make a file of this many bytes without writing them.
            "size" => {
                let (size, name) = rest.split_once(' ').ok_or("a size and a name")?;
                File::create(name)?.set_len(size.parse()?)?;
            }
            // Let a file grow to 3 MB in steps.
            "grow" => {
                let mut file = File::create(rest)?;
                for _ in 0..30 {
                    file.write_all(&[b'x'; 100_000])?;
                    thread::sleep(Duration::from_millis(5));
                }
            }
            // Write to the file named by a `-rd <variable>=<path>` argument.
            "report" => fs::write(variable(&arguments, rest)?, "<report-database/>")?,
            "append" => File::options().append(true).open(variable(&arguments, rest)?)?.write_all(b"more")?,
            // Everything this program was given.
            "describe" => {
                let mut input = Vec::new();
                io::stdin().read_to_end(&mut input)?;
                let mut text = format!("stdin {}\ncwd {}\n", input.len(), env::current_dir()?.display());
                arguments.iter().for_each(|argument| text.push_str(&format!("argument {argument}\n")));
                env::vars().for_each(|(name, value)| text.push_str(&format!("variable {name}={value}\n")));
                fs::write(rest, text)?;
            }
            "exit" => exit(rest.parse()?),
            "abort" => std::process::abort(),
            _ => return Err(format!("unknown verb {verb:?}").into()),
        }
        io::stdout().flush()?;
    }
    Ok(())
}

/// Let a file grow for as long as this process lives, so that a test sees whether it does. A file
/// named `stop` ends it.
fn heartbeat(path: &Path) -> Result<(), Box<dyn Error>> {
    let mut file = File::create(path)?;
    for _ in 0..HANG.as_millis() / BEAT.as_millis() {
        if Path::new("stop").exists() {
            break;
        }
        file.write_all(b".")?;
        thread::sleep(BEAT);
    }
    Ok(())
}

fn variable(arguments: &[String], name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let values = arguments.iter().filter_map(|argument| argument.split_once('=')).find(|(found, _)| *found == name);
    Ok(values.ok_or("no such variable")?.1.into())
}
