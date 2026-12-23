//! How well the memory search finds Korean text, measured with two sets of
//! made-up memories and questions (`tests/fixtures/memory_search_ko.toml` and
//! `memory_search_ko_holdout.toml`, which also hold the proposed pass mark).
//! The test fails only when a store finds less than the numbers written there,
//! or when the looser search changes an answer of the exact one. To see the scores and every question that
//! went wrong:
//!
//! `cargo test --test memory_search_ko -- --nocapture`
mod common;
use seogo::store::Workspace;
use seogo::tools::{self, NewMemory};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Set {
    goal: Goal,
    /// Kind of question: [found, clean].
    now: BTreeMap<String, [usize; 2]>,
    /// Key: (owner, text).
    memories: BTreeMap<String, (String, String)>,
    /// Kind: (search text, keys of the answers).
    questions: BTreeMap<String, Vec<(String, Vec<String>)>>,
}

/// In percent.
#[derive(Deserialize)]
struct Goal {
    found: usize,
    clean: usize,
    found_per_kind: usize,
}

/// Kind: (found, clean, questions).
type Scores = BTreeMap<String, (usize, usize, usize)>;

/// Question: the keys of what was found, in order.
type Answers = BTreeMap<String, Vec<String>>;

fn measure(set: &Set, backend: &str) -> (Scores, Answers) {
    let fx = common::fixture();
    let from = "backend = \"markdown\"\npath = \"memories\"\n";
    let cfg = fx.read("seogo.toml");
    assert!(cfg.contains(from));
    if backend == "sqlite" {
        fx.write("seogo.toml", &cfg.replacen(from, "backend = \"sqlite\"\npath = \"memdb/memory.db\"\n", 1));
    }
    let ws = Workspace::open(fx.root(), None).unwrap();
    let mut keys = BTreeMap::new();
    for (key, (owner, text)) in &set.memories {
        let v = tools::memory_add(&ws, NewMemory { owner, text, source: "test", ..Default::default() }).unwrap_or_else(|e| panic!("{key}: {e}"));
        keys.insert(v["item"]["id"].as_str().unwrap().to_string(), key.as_str());
    }
    assert_eq!(keys.len(), set.memories.len());
    let memory = ws.memory().unwrap().unwrap();
    let (mut scores, mut answers_of) = (Scores::new(), Answers::new());
    for (kind, questions) in &set.questions {
        let score = scores.entry(kind.clone()).or_default();
        for (ask, answers) in questions {
            let want: BTreeSet<&str> = answers.iter().map(String::as_str).collect();
            assert!(want.iter().all(|k| set.memories.contains_key(*k)), "{ask}: unknown answer");
            let v = tools::memory_search(&ws, ask, None, false).unwrap();
            let items = v["items"].as_array().unwrap();
            // what holds every word is the whole answer, and never marked
            let exact = serde_json::to_value(memory.search(ask, None, false).unwrap()).unwrap();
            let none = exact.as_array().unwrap().is_empty();
            assert!(none || v["items"] == exact, "{ask}: {v}");
            assert_eq!(v["similar"] == true, none && !items.is_empty(), "{ask}: {v}");
            assert_eq!(v.get("similar").is_some(), v.get("note").is_some(), "{ask}: {v}");
            let found = items.iter().map(|i| i["text"].as_str().unwrap().to_string()).collect();
            answers_of.insert(ask.clone(), found);
            // the fixture's own memories never answer one of these questions
            let got: BTreeSet<&str> = items.iter().map(|i| keys.get(i["id"].as_str().unwrap()).copied().unwrap_or("?")).collect();
            let (missed, wrong): (Vec<_>, Vec<_>) = (want.difference(&got).collect(), got.difference(&want).collect());
            score.0 += usize::from(missed.is_empty());
            score.1 += usize::from(wrong.is_empty());
            score.2 += 1;
            if !missed.is_empty() || !wrong.is_empty() {
                println!("{backend} {kind} \"{ask}\": missed {missed:?}, wrong {wrong:?}");
            }
        }
    }
    (scores, answers_of)
}

#[test]
fn korean_search_is_no_worse_than_before() {
    no_worse(include_str!("fixtures/memory_search_ko.toml"));
}

#[test]
fn korean_search_is_no_worse_for_the_second_set() {
    no_worse(include_str!("fixtures/memory_search_ko_holdout.toml"));
}

fn no_worse(set: &str) {
    let set: Set = toml::from_str(set).unwrap();
    let (mut worse, mut answers) = (Vec::new(), Vec::new());
    for backend in ["markdown", "sqlite"] {
        let (scores, found) = measure(&set, backend);
        answers.push(found);
        let percent = |n: usize, of: usize| 100 * n / of;
        let (mut found, mut clean, mut of, mut low) = (0, 0, 0, Vec::new());
        println!("\n{backend:12} found clean    of");
        for (kind, &(f, c, n)) in &scores {
            println!("{kind:12} {f:5} {c:5} {n:5}");
            (found, clean, of) = (found + f, clean + c, of + n);
            if percent(f, n) < set.goal.found_per_kind {
                low.push(kind.as_str());
            }
            let now = set.now.get(kind).unwrap_or_else(|| panic!("no numbers for {kind} under [now]"));
            if f < now[0] || c < now[1] {
                worse.push(format!("{backend} {kind}: found {f}, clean {c}; before {} and {}", now[0], now[1]));
            } else if f > now[0] || c > now[1] {
                println!("{:12} better than [now] says: raise the numbers there", "");
            }
        }
        println!("{:12} {found:5} {clean:5} {of:5}", "all");
        println!(
            "goal: found {}% (now {}%), clean {}% (now {}%), found {}% of every kind (below: {})\n",
            set.goal.found,
            percent(found, of),
            set.goal.clean,
            percent(clean, of),
            set.goal.found_per_kind,
            low.join(", ")
        );
    }
    assert_eq!(answers[0], answers[1], "the two stores answer the same");
    assert!(worse.is_empty(), "the search got worse (run with --nocapture for the questions):\n{}", worse.join("\n"));
}
