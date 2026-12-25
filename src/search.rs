//! In-memory full-text search over node docs and string fields.

use crate::graph::{Graph, Node};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct Passage {
    pub doc: String,
    pub path: String,
    pub line: usize,
    pub snippet: String,
}

#[derive(Debug, Serialize)]
pub struct Hit {
    #[serde(rename = "type")]
    pub ty: String,
    pub id: String,
    pub label: String,
    pub status: String,
    pub score: usize,
    pub passages: Vec<Passage>,
}

/// Every term must occur somewhere in the node (docs or string fields);
/// passages are paragraphs containing at least one term, best first. `wanted`: which
/// nodes are looked at.
pub fn search(g: &Graph, text: &str, types: &[String], wanted: impl Fn(&Node) -> bool, limit: usize, snippet_chars: usize) -> Vec<Hit> {
    let terms: Vec<String> = text.split_whitespace().map(|t| t.to_lowercase()).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let nodes: Vec<&Node> = g.nodes.iter().filter(|n| (types.is_empty() || types.contains(&n.ty)) && wanted(n)).collect();
    crate::page::warm(nodes.iter().flat_map(|n| &n.docs));
    for n in nodes {
        let fields_text: String = n
            .fields
            .iter()
            .filter(|(k, _)| !k.starts_with('_'))
            .map(|(_, v)| match v {
                Value::String(s) => s.to_lowercase(),
                Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ").to_lowercase(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        let lower: Vec<_> = n.docs.iter().map(|d| d.lower()).collect();
        let all = terms
            .iter()
            .all(|t| fields_text.contains(t.as_str()) || n.label.to_lowercase().contains(t.as_str()) || lower.iter().any(|d| d.contains(t.as_str())));
        if !all {
            continue;
        }
        let mut passages: Vec<(usize, Passage)> = Vec::new();
        for (d, lower) in n.docs.iter().zip(&lower) {
            if !terms.iter().any(|t| lower.contains(t.as_str())) {
                continue;
            }
            let mut line_no = 1;
            for para in d.text().split("\n\n") {
                let lower = para.to_lowercase();
                let found = terms.iter().filter(|t| lower.contains(t.as_str())).count();
                if found > 0 {
                    passages.push((
                        found,
                        Passage { doc: d.name.clone(), path: d.path.clone(), line: line_no, snippet: snippet(para, &lower, &terms, snippet_chars) },
                    ));
                }
                line_no += para.matches('\n').count() + 2;
            }
        }
        passages.sort_by_key(|p| std::cmp::Reverse(p.0));
        let score = passages.iter().map(|p| p.0).sum::<usize>() + terms.iter().filter(|t| fields_text.contains(t.as_str())).count() * 2;
        hits.push(Hit {
            ty: n.ty.clone(),
            id: n.id.clone(),
            label: n.label.clone(),
            status: n.get_str("status"),
            score,
            passages: passages.into_iter().take(3).map(|p| p.1).collect(),
        });
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.id.cmp(&b.id)));
    hits.truncate(limit);
    hits
}

fn snippet(para: &str, lower: &str, terms: &[String], max: usize) -> String {
    let pos = terms.iter().filter_map(|t| lower.find(t.as_str())).min().unwrap_or(0);
    // map byte offset in lowercase text to a char offset (approximation for non-ASCII case changes)
    let char_pos = lower[..pos].chars().count();
    let chars: Vec<char> = para.chars().collect();
    let start = char_pos.saturating_sub(max / 3);
    let end = (start + max).min(chars.len());
    let mut s: String = chars[start.min(chars.len())..end].iter().collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 {
        s.insert(0, '…');
    }
    if end < chars.len() {
        s.push('…');
    }
    s
}
