//! A contrast can rename an existing scoped object. The old name must match the
//! last accepted declaration, unless this utterance explicitly names the object.
use super::recap_name;
use serde_json::{Value, json};

fn tentative(words: &str) -> bool {
    let lower = words.to_lowercase();
    [
        "如果",
        "假如",
        "要不要",
        "也许",
        "要是",
        "要不",
        "能不能改",
        "可不可以改",
        "想改成",
        "还没决定",
        "可能叫",
        "maybe",
        "what if",
        "might",
        "could we",
        "should we",
        "what should",
        "not sure",
        "thinking of",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

fn other_object(words: &str) -> bool {
    let lower = words.to_lowercase();
    if let Some((subject, _)) = words
        .split_once("不是")
        .or_else(|| words.split_once("不叫"))
    {
        let subject = subject.trim();
        if (subject.starts_with('那') || subject.starts_with('这'))
            && !matches!(subject, "那" | "这" | "那个" | "这个")
            && ![
                "作品", "项目", "队名", "队伍", "故事", "画作", "名字", "东西", "实验",
            ]
            .iter()
            .any(|n| subject.contains(n))
        {
            return true;
        }
    }
    [
        "那个公园",
        "这座公园",
        "两盆",
        "这盆",
        "盆里面",
        "展厅",
        "那个站点",
        "第一站",
        "下一站",
        "站名",
        "书架标签",
        "那本叫",
        "角色的名字",
        "主角名",
        "人物名",
        "队员名",
        "its character",
        "our character",
        "the character",
        "the park",
        "the stop",
        "the label",
        "the pot",
    ]
    .iter()
    .any(|p| lower.contains(p))
}

fn title(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    let result = if let Some((open, close)) = [
        ('“', '”'),
        ('「', '」'),
        ('《', '》'),
        ('"', '"'),
        ('‘', '’'),
        ('\'', '\''),
    ]
    .into_iter()
    .find(|(open, _)| trimmed.starts_with(*open))
    {
        trimmed[open.len_utf8()..].split_once(close)?.0
    } else {
        let raw = trimmed
            .trim_end_matches(['！', '!', '。', '.', '呀', '哦', '啦', '呢', '吧'])
            .trim();
        let raw = raw.strip_suffix(" now").unwrap_or(raw);
        if raw.chars().count() > 2 && !raw.ends_with("知了") {
            raw.strip_suffix('了').unwrap_or(raw)
        } else {
            raw
        }
    }
    .trim();
    if result.is_empty()
        || result.chars().count() > 40
        || result.split_whitespace().count() > 7
        || result.contains(['?', '？', '：', ':'])
        || [
            "什么",
            "哪个",
            "哪里",
            "啥",
            "怎么",
            "还没",
            "不知道",
            "要不",
        ]
        .iter()
        .any(|k| result.contains(k))
    {
        return None;
    }
    Some(result)
}

fn negative(clause: &str) -> Option<&str> {
    let lower = clause.to_ascii_lowercase();
    [
        "不是",
        "不叫",
        "不再叫",
        "旧名字是",
        "旧名是",
        "原名是",
        "not ",
    ]
    .iter()
    .filter_map(|key| lower.rfind(key).map(|at| at + key.len()))
    .max()
    .and_then(|at| title(&clause[at..]))
}

fn positive(clause: &str, allow_bare: bool) -> Option<&str> {
    let lower = clause.to_ascii_lowercase();
    if negative(clause).is_some() {
        return None;
    }
    for marker in [
        "新名字叫",
        "新名字是",
        "现在改叫",
        "改名叫",
        "现在叫",
        "应该是",
        "那个叫",
        "改叫",
        "叫",
        "是",
        "it's called ",
        "it’s called ",
        "it is called ",
        "we call it ",
        "we named it ",
        "it's ",
        "it’s ",
        "it is ",
    ] {
        if let Some(at) = lower.rfind(marker) {
            return title(&clause[at + marker.len()..]);
        }
    }
    (allow_bare
        && clause.split_whitespace().count() <= 5
        && clause.chars().count() <= 40
        && !clause.contains(['我', '你', '们']))
    .then(|| title(clause))
    .flatten()
}

fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
        || a.trim_start_matches("the ")
            .eq_ignore_ascii_case(b.trim_start_matches("the "))
}

fn contrast<'a>(words: &'a str, previous: Option<&str>, scope: &str) -> Option<(&'a str, bool)> {
    let clauses: Vec<_> = words
        .split([
            '，', ',', '。', '!', '！', '?', '？', ';', '；', '—', '…', '.',
        ])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    for pair in clauses.windows(2).rev() {
        let (old, new) = if let Some(old) = negative(pair[0]) {
            (old, positive(pair[1], false))
        } else if let Some(old) = negative(pair[1]) {
            (old, positive(pair[0], true))
        } else {
            continue;
        };
        let Some(new) = new else { continue };
        if same_name(old, new)
            || tentative(pair[0])
            || tentative(pair[1])
            || other_object(pair[0])
            || other_object(pair[1])
        {
            continue;
        }
        if previous.is_some_and(|known| same_name(known, old)) {
            return Some((new, true));
        }
        let subject = if words.contains("队名") || words.to_ascii_lowercase().contains("team name")
        {
            Some("team")
        } else if words.contains("作品")
            || words.contains("这个故事")
            || words.to_ascii_lowercase().contains(" story")
        {
            Some("project")
        } else {
            None
        };
        if subject == Some(scope)
            && ["名字", "作品", "called", "队名"]
                .iter()
                .any(|k| words.to_lowercase().contains(k))
        {
            return Some((new, false));
        }
    }
    None
}

pub(super) fn apply(
    previous: &mut Option<Value>,
    quote: &Value,
    preceding: Option<&Value>,
    scope: &str,
    sid: &str,
    depth: usize,
) {
    let Some(words) = quote["words"].as_str() else {
        return;
    };
    let prior = previous.as_ref().and_then(|v| v["name"].as_str());
    let pair = contrast(words, prior, scope);
    let previous_question = preceding.filter(|q| {
        let words = q["words"].as_str().unwrap_or("");
        ["作品", "我们的故事", "我们的画", "我们这部"]
            .iter()
            .any(|x| words.contains(x))
            && ["叫什么", "叫什么名字", "作品名是什么"]
                .iter()
                .any(|x| words.contains(x))
    });
    // A quoted title may also correct the work the child named in their
    // immediately preceding account of creating or performing it.
    let same_work = preceding.filter(|q| {
        prior.is_some_and(|name| q["words"].as_str().is_some_and(|s| s.contains(name)))
            && ["我配", "我演", "我写", "我画", "我做的", "我们的作品"]
                .iter()
                .any(|marker| words.contains(marker))
            && !other_object(words)
    });
    let title_witness = previous_question.or(same_work);
    let explicit_title = (scope == "project" && title_witness.is_some())
        .then(|| {
            let response = words
                .trim()
                .strip_prefix("是《")
                .or_else(|| words.trim().strip_prefix("叫《"))?;
            let (n, _) = response.split_once('》')?;
            (!n.is_empty() && n.chars().count() <= 40).then_some(n)
        })
        .flatten();
    let (name, dependent) = if let Some(n) = explicit_title {
        (Some(n), previous_question.is_none())
    } else if let Some((name, dependent)) = pair {
        (Some(name), dependent)
    } else {
        let Some((_, name)) = recap_name::declaration(words, scope) else {
            return;
        };
        // A bare "now called X" can refer to a place, pot or character. When
        // the clause leaves the object implicit, retain the prior type witness.
        let implicit = ["现在叫", "现在改叫", "改名叫", "改叫", "现在正式叫"]
            .iter()
            .any(|m| words.contains(m))
            && !["作品", "故事", "队名", "曲子", "项目", "实验"]
                .iter()
                .any(|m| words.contains(m));
        let declaration_clause = name
            .and_then(|n| {
                words
                    .split(['。', '!', '！', '?', '？', ';', '；', '.'])
                    .find(|clause| clause.contains(n))
            })
            .unwrap_or(words);
        if other_object(declaration_clause) || (implicit && prior.is_none()) {
            return;
        }
        let name = name.and_then(|v| title(v.split(['—', '…']).next().unwrap_or(v)));
        (name, implicit)
    };
    let lower = words.to_lowercase();
    let proposed = name.is_some_and(|n| {
        words.match_indices(n).any(|(at, _)| {
            let rest = words[at + n.len()..]
                .trim_start_matches([
                    '”', '」', '》', '"', '’', '，', ',', '。', '.', '！', '!', ' ', '吧',
                ])
                .to_lowercase();
            [
                "可以吗",
                "这样行吗",
                "这样好吗",
                "is that okay",
                "would that work",
            ]
            .iter()
            .any(|m| rest.starts_with(m))
        })
    });
    if let Some(n) = name {
        let asks_if_named = n.ends_with('吗') || n.ends_with('么');
        let unresolved = [
            "还没决定叫",
            "还没定名字",
            "名字还没定",
            "尚未决定名字",
            "not settled on the name",
            "haven't decided on a name",
        ]
        .iter()
        .any(|m| lower.contains(m));
        if asks_if_named || unresolved || (proposed && prior.is_some_and(|p| !same_name(p, n))) {
            return;
        }
        if dependent && prior.is_some_and(|p| same_name(p, n)) {
            return;
        }
    }
    let mut item = json!({"kind":"project","subject":scope,"name":name,"text":words,"source_event_id":quote["event_id"],
        "source_version":quote["event_version"],"session_id":sid,"ancestor_depth":depth});
    if proposed && pair.is_none() && explicit_title.is_none() {
        item["name_status"] = json!("suggested");
    }
    if dependent && let Some(old) = previous.as_ref() {
        let mut chain = old["name_lineage"].as_array().cloned().unwrap_or_default();
        chain.push(json!({"event_id":old["source_event_id"],"event_version":old["source_version"],"session_id":old["session_id"],"ancestor_depth":old["ancestor_depth"]}));
        item["name_lineage"] = json!(chain);
    }
    if explicit_title.is_some()
        && let Some(q) = title_witness
    {
        let edges = item
            .as_object_mut()
            .unwrap()
            .entry("name_lineage")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap();
        if !edges.iter().any(|e| e["event_id"] == q["event_id"]) {
            edges.push(json!({"event_id":q["event_id"],"event_version":q["event_version"],"session_id":sid,"ancestor_depth":depth}));
        }
    }
    *previous = Some(item);
}
