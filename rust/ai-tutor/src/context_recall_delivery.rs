//! Answers to explicit questions about recorded activity facts. The Workstation
//! registers the exact context and the Store rechecks each event and rename chain.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

struct Asked {
    name: bool,
    observed: bool,
    plan: bool,
    team: bool,
}

fn contains(s: &str, choices: &[&str]) -> bool {
    choices.iter().any(|p| s.contains(p))
}

fn requested(words: &str) -> Option<Asked> {
    static OBSERVED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"做(?:到|完|了|过|的|的是|了和还没做的)(?:了)?(?:什么|哪些|哪|啥)|做到哪|怎么做过|做了和还没做|完成了哪些|走到哪|实际动手做|真的做出来了吗|(?:录|写|画|拍|试)了哪些|",
        r"(?i)what (?:did|have|had) (?:we|you|i) (?:actually |already |really )?(?:do|done|make|finish|try)|how far did|where (?:were we|did we leave off)"
    )).unwrap()
    });
    static PLAN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
        r"(?:什么|哪些|哪部分|哪一?步|啥).{0,8}(?:没|还没|还未|没弄)|还没做的.{0,6}什么|没做的分别|",
        r"(?:定的|说的|记的)(?:下一步|计划)|(?:我们|我的|当时的|上次的)(?:下一步|计划).{0,8}(?:是什么|是啥|记得吗)|",
        r"(?i)what.{0,28}(?:haven't|have not|left to do|still left|still not done|was (?:our|my) plan|did we plan|was (?:our |the )?next)"
    )).unwrap()
    });
    let q = words.to_lowercase().replace('’', "'");
    if contains(
        &q,
        &[
            "别说了",
            "先停",
            "想休息",
            "不想继续",
            "不要回答",
            "不要告诉",
            "先别告诉",
            "好害怕",
            "很生气",
            "特别生气",
            "let's stop",
            "need a break",
            "don't tell me",
            "stop talking",
        ],
    ) {
        return None;
    }
    let history = contains(
        &q,
        &[
            "上次",
            "上回",
            "上节",
            "上一节",
            "以前",
            "之前",
            "先前",
            "记得",
            "记不清",
            "记不大清",
            "我忘了",
            "来着",
            "当时",
            "last time",
            "last session",
            "last lesson",
            "previous",
            "earlier",
            "remember",
            "again",
            "had we",
            "we were working on",
        ],
    );
    let asks = contains(
        &q,
        &[
            "?",
            "？",
            "告诉我",
            "想知道",
            "提醒我",
            "我忘了",
            "来着",
            "记不清",
            "叫什么",
            "叫啥",
            "做到哪",
            "what ",
            "what's",
            "where did",
            "how far",
        ],
    );
    if !asks {
        return None;
    }
    // A lesson theme does not turn a request for new advice into a recall query.
    if q.trim_start().starts_with("什么是")
        || contains(
            &q,
            &[
                "这是什么意思",
                "为什么叫",
                "可以叫什么",
                "应该叫",
                "给我起名",
                "给我取名",
                "帮我起名",
                "帮我取名",
                "帮我设计",
                "请演示",
                "能不能演示",
                "what does",
                "why is it called",
                "can you suggest a name",
                "what should we call",
                "how do i",
                "can you explain why",
                "help me build",
                "show me how",
            ],
        )
    {
        return None;
    }
    let name_word = contains(
        &q,
        &[
            "叫什么",
            "叫啥",
            "什么名字",
            "名字是什么",
            "作品名是什么",
            "名字是啥",
            "叫什么来着",
            "起好名字没",
            "起名字了吗",
            "起名了吗",
            "what did you name",
            "what did we name",
            "what did i name",
            "what's the name",
            "what is the name",
            "what was the name",
            "what was it called",
            "what did we call",
            "game called",
            "project called",
            "story called",
            "work called",
            "ferry called",
            "drawing called",
        ],
    );
    let project = contains(
        &q,
        &[
            "作品",
            "故事",
            "画",
            "曲子",
            "小段",
            "实验",
            "播报",
            "我们那个",
            "上次那个",
            "咱们这个",
            "队名",
            "我们队",
            "our project",
            "our story",
            "our work",
            "our drawing",
            "our song",
            "your drawing",
            "your ferry",
            "our ferry",
            "our team",
            "my story",
            "my work",
        ],
    );
    let team = contains(&q, &["队名", "我们队", "our team", "team name"]);
    let foreign = contains(
        &q,
        &[
            "我的名字",
            "我叫什么",
            "老师叫什么",
            "角色叫什么",
            "主角叫什么",
            "这两盆",
            "那两盆",
            "这个展厅",
            "那座公园",
            "my own name",
            "my friend's name",
            "the character's name",
            "my teacher's name",
        ],
    );
    let name = name_word && !foreign && (history || project);
    let observed = history && OBSERVED.is_match(&q);
    let plan = history && PLAN.is_match(&q);
    (name || observed || plan).then_some(Asked {
        name,
        observed,
        plan,
        team,
    })
}

pub(crate) fn verified_recall_answer(request: &Value) -> Option<Value> {
    let ctx = &request["context"];
    let question = ctx["user_input"].as_str()?;
    let asked = requested(question)?;
    let evidence = ctx["evidence"].as_array()?;
    let current = ctx["current_user_event_id"].as_str()?;
    if !evidence.iter().any(|e| {
        e["event_id"] == current
            && e["session_relation"] == "current"
            && e["event_status"] == "active"
    }) {
        return None;
    }
    let facts = ctx["activity_recall"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut lines = Vec::new();
    let mut ids = Vec::new();
    let en = recall_uses_english(ctx);
    let mut cite = |row: &Value| -> Option<()> {
        let id = row["source_event_id"].as_str()?;
        let source = evidence.iter().find(|e| {
            e["event_id"] == id
                && e["event_version"] == row["source_version"]
                && e["event_kind"] == "learner_statement"
                && e["event_status"] == "active"
                && e["session_id"] == row["session_id"]
                && e["ancestor_depth"] == row["ancestor_depth"]
                && matches!(
                    e["session_relation"].as_str(),
                    Some("current" | "selected_ancestor")
                )
        })?;
        if !ids.contains(&source["event_id"]) {
            ids.push(source["event_id"].clone());
        }
        Some(())
    };
    if asked.name {
        let project = facts
            .iter()
            .find(|r| r["kind"] == "project" && r["subject"] == "project");
        let team = facts
            .iter()
            .find(|r| r["kind"] == "project" && r["subject"] == "team");
        let slots = if asked.team {
            vec![(true, team)]
        } else {
            let mut slots = vec![(false, project)];
            if project.is_none() && team.is_some() {
                slots.push((true, team));
            }
            slots
        };
        for (is_team, row) in slots {
            if let Some(row) = row {
                cite(row)?;
            }
            let name = row.and_then(|r| r["name"].as_str());
            if let Some(n) = name
                && row.is_some_and(|r| r["name_status"] == "suggested")
            {
                lines.push(if en {
                    format!("You suggested “{n}”. These records don't show a final choice.")
                } else {
                    format!("你当时提过“{n}”，记录里还没有正式定名的确认。")
                });
                continue;
            }
            lines.push(match (en, is_team, name) {
                (false, false, Some(n)) => format!("你当时给作品取的名字是“{n}”。"),
                (false, true, Some(n)) => format!("你说过，队名是“{n}”。"),
                (false, false, None) => "从这些活动记录里，我还不能确认正式的作品名。".into(),
                (false, true, None) => "从这些活动记录里，我还不能确认队名。".into(),
                (true, false, Some(n)) => format!("You called your work “{n}”."),
                (true, true, Some(n)) => format!("You said your team was called “{n}”."),
                (true, false, None) => {
                    "I can't find a confirmed title for your work in these activity records.".into()
                }
                (true, true, None) => {
                    "I can't find a confirmed team name in these activity records.".into()
                }
            });
        }
    }
    for (wanted, kind) in [(asked.observed, "reported"), (asked.plan, "planned")] {
        if !wanted {
            continue;
        }
        let row = facts.iter().find(|r| r["kind"] == kind);
        if let Some(row) = row {
            cite(row)?;
            let detail = row["detail"].as_str()?.trim();
            if detail.is_empty() || !row["text"].as_str()?.contains(detail) {
                return None;
            }
            let lead = match (en, kind) {
                (true, "reported") => "You described what you did",
                (true, _) => "For next time, you said",
                (false, "reported") => "说到已经做过的事，你当时说",
                (false, _) => "说到下一步，你当时的打算是",
            };
            lines.push(if en {
                format!("{lead}: “{detail}”")
            } else {
                format!("{lead}：“{detail}”")
            });
        } else {
            lines.push(
                match (en, kind) {
                    (true, "reported") => "I can't verify a completed step from these records.",
                    (true, _) => "I can't verify a next step from these records.",
                    (false, "reported") => "记录里还没有能核实的已做步骤。",
                    (false, _) => "记录里还没有能核实的下一步计划。",
                }
                .into(),
            );
        }
    }
    let text = lines.join(if en { " " } else { "" });
    Some(
        json!({"schema_version":"1.0","request_id":request["request_id"],"reply_text":text,"teaching_move":"answer",
        "needs_clarification":false,"used_evidence_ids":ids,"memory_candidates":[],"task_update_candidates":[]}),
    )
}

/// Preserve an exact, source-supported name response. Any additional claims in
/// a draft need proof as well, so they do not pass this comparison by substring.
pub(crate) fn supported_recall_wording(request: &Value, draft: &Value, answer: &Value) -> bool {
    let Some(words) = draft["reply_text"].as_str() else {
        return false;
    };
    let normalize = |s: &str| {
        s.chars()
            .filter(|c| {
                !c.is_whitespace()
                    && !matches!(
                        c,
                        '“' | '”'
                            | '‘'
                            | '’'
                            | '「'
                            | '」'
                            | '《'
                            | '》'
                            | '\''
                            | '"'
                            | '。'
                            | '.'
                            | '!'
                            | '！'
                    )
            })
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let actual = normalize(words);
    if words.trim() == s(answer, "reply_text").trim() {
        return true;
    }
    let ctx = &request["context"];
    let Some(asked) = requested(s(ctx, "user_input")) else {
        return false;
    };
    if !asked.name || asked.observed || asked.plan {
        return false;
    }
    let scope = if asked.team { "team" } else { "project" };
    let Some(name) = ctx["activity_recall"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| {
            r["kind"] == "project" && r["subject"] == scope && r["name_status"] != "suggested"
        })
        .and_then(|r| r["name"].as_str())
    else {
        return false;
    };
    if !words.to_lowercase().contains(&name.to_lowercase()) {
        return false;
    }
    if actual == normalize(name) {
        return true;
    }
    let frames: &[&str] = match (recall_uses_english(ctx), asked.team) {
        (true, true) => &["Your team was called ", "Your team name was "],
        (false, true) => &["队名是", "我们的队名是", "你们队叫"],
        (true, false) => &[
            "Your work was called ",
            "You named it ",
            "Our project was called ",
            "You called your project ",
        ],
        (false, false) => &[
            "作品叫",
            "我们的作品叫",
            "你的作品叫",
            "上次的作品叫",
            "上次我们的作品叫",
            "你给作品起名叫",
        ],
    };
    frames
        .iter()
        .any(|prefix| actual == normalize(&format!("{prefix}{name}")))
}
