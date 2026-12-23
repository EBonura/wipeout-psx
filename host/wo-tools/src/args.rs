//! A small command-line parser with argparse's behaviour where the old
//! Python tools relied on it: `--name value`, `--name=value`, unambiguous
//! prefixes, `-h`/`--help`, positionals, and exit status 2 on misuse.

use std::collections::HashMap;

use crate::util::{Error, Result};

/// One option.
struct Spec {
    name: &'static str,
    takes_value: bool,
    help: &'static str,
}

/// A command's options and positionals.
pub struct Parser {
    prog: &'static str,
    about: &'static str,
    specs: Vec<Spec>,
    positionals: Vec<&'static str>,
}

/// The parsed command line.
#[derive(Debug, Default)]
pub struct Args {
    values: HashMap<&'static str, String>,
    flags: Vec<&'static str>,
    positionals: Vec<String>,
}

impl Parser {
    /// A parser for `prog`, described by `about` in `--help`.
    pub fn new(prog: &'static str, about: &'static str) -> Self {
        Self {
            prog,
            about,
            specs: Vec::new(),
            positionals: Vec::new(),
        }
    }

    /// An option that takes a value.
    pub fn value(mut self, name: &'static str, help: &'static str) -> Self {
        self.specs.push(Spec {
            name,
            takes_value: true,
            help,
        });
        self
    }

    /// A switch.
    pub fn flag(mut self, name: &'static str, help: &'static str) -> Self {
        self.specs.push(Spec {
            name,
            takes_value: false,
            help,
        });
        self
    }

    /// A required positional argument.
    pub fn positional(mut self, name: &'static str) -> Self {
        self.positionals.push(name);
        self
    }

    fn usage(&self) -> String {
        let mut usage = format!("usage: {}", self.prog);
        for spec in &self.specs {
            if spec.takes_value {
                usage += &format!(
                    " [{} {}]",
                    spec.name,
                    spec.name
                        .trim_start_matches('-')
                        .to_uppercase()
                        .replace('-', "_")
                );
            } else {
                usage += &format!(" [{}]", spec.name);
            }
        }
        for name in &self.positionals {
            usage += &format!(" {name}");
        }
        usage
    }

    /// Exit status 2 with argparse's message shape.
    pub fn error(&self, message: impl AsRef<str>) -> Error {
        Error {
            message: format!(
                "{}\n{}: error: {}",
                self.usage(),
                self.prog,
                message.as_ref()
            ),
            status: 2,
        }
    }

    fn help(&self) -> String {
        let mut text = format!(
            "{}\n\n{}\n\noptions:\n  -h, --help  show this help message and exit\n",
            self.usage(),
            self.about.trim_end()
        );
        for spec in &self.specs {
            text += &format!("  {}  {}\n", spec.name, spec.help);
        }
        text
    }

    fn find(&self, name: &str) -> Result<&Spec> {
        if let Some(spec) = self.specs.iter().find(|s| s.name == name) {
            return Ok(spec);
        }
        let candidates: Vec<&Spec> = self
            .specs
            .iter()
            .filter(|s| s.name.starts_with(name))
            .collect();
        match candidates.as_slice() {
            [one] => Ok(one),
            [] => Err(self.error(format!("unrecognized arguments: {name}"))),
            many => {
                let names: Vec<&str> = many.iter().map(|s| s.name).collect();
                Err(self.error(format!(
                    "ambiguous option: {name} could match {}",
                    names.join(", ")
                )))
            }
        }
    }

    /// Parse `argv` (without the program and command names). `--help`
    /// prints the help and exits.
    pub fn parse(&self, argv: &[String]) -> Result<Args> {
        let mut args = Args::default();
        let mut it = argv.iter();
        while let Some(word) = it.next() {
            if word == "-h" || word == "--help" {
                print!("{}", self.help());
                std::process::exit(0);
            }
            if word.starts_with("--") && word.len() > 2 {
                let (name, inline) = match word.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (word.as_str(), None),
                };
                let spec = self.find(name)?;
                if spec.takes_value {
                    let value = match inline {
                        Some(value) => value,
                        None => it.next().cloned().ok_or_else(|| {
                            self.error(format!("argument {}: expected one argument", spec.name))
                        })?,
                    };
                    args.values.insert(spec.name, value);
                } else {
                    if inline.is_some() {
                        return Err(self
                            .error(format!("argument {}: ignored explicit argument", spec.name)));
                    }
                    args.flags.push(spec.name);
                }
            } else {
                args.positionals.push(word.clone());
            }
        }
        if args.positionals.len() < self.positionals.len() {
            let missing = &self.positionals[args.positionals.len()..];
            return Err(self.error(format!(
                "the following arguments are required: {}",
                missing.join(", ")
            )));
        }
        if args.positionals.len() > self.positionals.len() {
            let extra = &args.positionals[self.positionals.len()..];
            return Err(self.error(format!("unrecognized arguments: {}", extra.join(" "))));
        }
        Ok(args)
    }

    /// An integer option, or `None` when absent.
    pub fn int(&self, args: &Args, name: &'static str) -> Result<Option<i128>> {
        match args.values.get(name) {
            None => Ok(None),
            Some(text) => parse_int(text)
                .map(Some)
                .ok_or_else(|| self.error(format!("argument {name}: invalid int value: '{text}'"))),
        }
    }

    /// A required option's value.
    pub fn required(&self, args: &Args, name: &'static str) -> Result<String> {
        args.value(name)
            .map(str::to_string)
            .ok_or_else(|| self.error(format!("the following arguments are required: {name}")))
    }
}

impl Args {
    /// The value of option `name`, if given.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// True when switch `name` was given.
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    /// The positional arguments, in order.
    pub fn positionals(&self) -> &[String] {
        &self.positionals
    }
}

/// Python's `int(text)`: optional sign, decimal digits, surrounding
/// whitespace and `_` separators between digits.
pub fn parse_int(text: &str) -> Option<i128> {
    let text = text.trim();
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return None;
    }
    let digits: String = digits.chars().filter(|&c| c != '_').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i128 = digits.parse().ok()?;
    Some(if negative { -value } else { value })
}
