//! Completing commands in a server's console. Servers have no way to ask for completions, but their
//! `help` lists every command there is, mods' and plugins' too, with what goes after it.
use std::collections::HashMap;

use bridge::message::ServerNames;

/// Completions shown at once, of what may be thousands of items.
const MOST: usize = 200;

#[derive(Default)]
pub struct Completer {
    /// What `help` said about the start of a command, by that. The commands themselves are under "".
    help: HashMap<String, Vec<String>>,
    names: ServerNames,
}

/// The words before the one being typed, and that.
fn split(line: &str) -> (Vec<&str>, &str) {
    let line = line.strip_prefix('/').unwrap_or(line);
    let start = line.rfind(' ').map_or(0, |space| space + 1);
    (line[..start].split_whitespace().collect(), &line[start..])
}

/// What there can be in one place of a usage: `[<count>]`, `(add|remove)` or `<targets>`.
fn choices(token: &str) -> impl Iterator<Item = &str> {
    token.trim_matches(['[', ']', '(', ')']).split('|')
}

impl Completer {
    pub fn set_names(&mut self, names: ServerNames) {
        self.names = names;
    }

    pub fn set_help(&mut self, about: String, lines: Vec<String>) {
        self.help.insert(about, lines);
    }

    /// Replaces an alias by the command it's for, from lines such as `/tp -> teleport`.
    fn about(&self, words: &[&str]) -> String {
        let mut words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        if let Some(first) = words.first_mut() {
            let commands = self.help.get("").map_or(&[][..], Vec::as_slice);
            let alias = commands.iter().find_map(|line| {
                let (name, target) = line.strip_prefix('/')?.split_once(" -> ")?;
                (name == first).then(|| target.trim_start_matches('/').to_owned())
            });
            if let Some(target) = alias {
                *first = target;
            }
        }
        words.join(" ")
    }

    /// What to ask `help` about before `line` can be completed.
    pub fn needs(&self, line: &str) -> Option<String> {
        if !self.help.contains_key("") {
            return Some(String::new());
        }
        let (words, _) = split(line);
        let about = self.about(&words);
        (!self.help.contains_key(&about)).then_some(about)
    }

    /// What the word being typed can become, as far as it's known.
    pub fn complete(&self, line: &str) -> Vec<String> {
        let (words, typed) = split(line);
        let about = self.about(&words);
        let depth = words.len();
        let mut found: Vec<String> = Vec::new();
        for usage in self.help.get(&about).into_iter().flatten() {
            let Some(token) = usage.strip_prefix('/').and_then(|usage| usage.split_whitespace().nth(depth)) else {
                continue;
            };
            if depth == 0 {
                found.push(token.to_owned());
                continue;
            }
            for choice in choices(token) {
                match choice.trim_matches(['[', ']']).strip_prefix('<').and_then(|name| name.strip_suffix('>')) {
                    Some(argument) => self.arguments(argument, &words, &mut found),
                    None if choice == "->" || choice == "..." => {},
                    None => found.push(choice.to_owned()),
                }
            }
        }
        let typed = typed.to_lowercase();
        // `diamond` finds `minecraft:diamond` as it does in the game
        let starts = |name: &str| {
            let name = name.to_lowercase();
            name.starts_with(&typed) || name.split_once(':').is_some_and(|(_, path)| path.starts_with(&typed))
        };
        found.retain(|name| starts(name));
        let mut seen = rustc_hash::FxHashSet::default();
        found.retain(|name| seen.insert(name.clone()));
        if depth == 0 {
            found.sort();
        }
        found.truncate(MOST);
        found
    }

    /// The values there can be for an argument, going by its name.
    fn arguments(&self, argument: &str, words: &[&str], found: &mut Vec<String>) {
        let argument = argument.to_lowercase();
        let has = |part: &str| argument.contains(part);
        let mut add = |values: &[&str]| found.extend(values.iter().map(|value| value.to_string()));
        if ["target", "player", "victim", "destination", "source"].iter().any(|part| has(part)) {
            // The lists of who may join don't take selectors
            if !matches!(words.first(), Some(&("whitelist" | "op" | "deop" | "ban" | "pardon"))) {
                add(&["@a", "@p", "@s", "@r", "@e"]);
            }
            found.extend(self.names.players.iter().cloned());
        } else if has("gamemode") {
            add(&["survival", "creative", "adventure", "spectator"]);
        } else if has("item") {
            found.extend(self.names.items.iter().cloned());
        } else if has("block") {
            found.extend(self.names.blocks.iter().cloned());
        } else if has("effect") {
            found.extend(self.names.effects.iter().cloned());
        } else if has("enchantment") {
            found.extend(self.names.enchantments.iter().cloned());
        } else if has("entity") {
            found.extend(self.names.entities.iter().cloned());
        } else if has("biome") {
            found.extend(self.names.biomes.iter().cloned());
        } else if has("dimension") {
            add(&["minecraft:overworld", "minecraft:the_nether", "minecraft:the_end"]);
        } else if argument == "command" && words == ["help"] {
            let commands = self.help.get("").into_iter().flatten();
            let commands = commands.filter_map(|line| line.strip_prefix('/')?.split_whitespace().next());
            found.extend(commands.map(str::to_owned));
        }
    }

    /// `line` with the word being typed replaced.
    pub fn replaced(line: &str, word: &str) -> String {
        let start = line.rfind([' ', '/']).map_or(0, |at| at + 1);
        // A slash inside a word isn't the one a command can start with
        let start = if line[..start].ends_with('/') && start != 1 {
            line.rfind(' ').map_or(0, |space| space + 1)
        } else {
            start
        };
        format!("{}{word}", &line[..start])
    }
}

/// What all of them start with, which can be filled in before there's a choice to make.
pub fn common_start(words: &[String]) -> &str {
    let Some((first, rest)) = words.split_first() else {
        return "";
    };
    let mut end = first.len();
    for word in rest {
        let same = first.char_indices().zip(word.chars()).find(|((_, a), b)| a != b);
        end = end.min(same.map_or(first.len().min(word.len()), |((at, _), _)| at));
    }
    &first[..end]
}
