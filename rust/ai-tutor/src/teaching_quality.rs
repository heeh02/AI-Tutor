//! Review the current words and an unpublished local draft. No child profile is written.
use super::*;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Reason {
    Requested,
    SeniorFollowup,
    WrongCorrection,
    RepeatedQuestion,
    PauseIgnored,
    TooManySteps,
    StillUnclear,
    PlanAsFact,
}

impl Reason {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Requested => "learner_requested_senior",
            Self::SeniorFollowup => "senior_followup_same_step",
            Self::WrongCorrection => "draft_missed_correction",
            Self::RepeatedQuestion => "draft_repeated_answered_question",
            Self::PauseIgnored => "draft_ignored_pause",
            Self::TooManySteps => "draft_exceeded_requested_help",
            Self::StillUnclear => "activity_still_unclear",
            Self::PlanAsFact => "draft_promoted_plan_to_fact",
        }
    }
    pub(super) fn advice(self) -> &'static str {
        match self {
            Self::Requested => {
                "The learner explicitly asked for the senior teacher. Answer the current question directly."
            }
            Self::SeniorFollowup => {
                "Continue helping with your previous step. Try a different example or approach."
            }
            Self::WrongCorrection => {
                "Use the learner's latest correction and distinguish it from the outdated description."
            }
            Self::RepeatedQuestion => {
                "Use information the learner already supplied. Give one concrete next step without asking the same question again."
            }
            Self::PauseIgnored => {
                "Respect the learner's request to pause. Let them choose when to resume."
            }
            Self::TooManySteps => {
                "The learner asked for a single hint. Give only one manageable next action."
            }
            Self::StillUnclear => {
                "The previous clarification did not resolve the ambiguity. State what is known and ask only for the single missing observable detail."
            }
            Self::PlanAsFact => {
                "Separate what the learner actually observed from an untested plan. Do not record the plan as completed."
            }
        }
    }
}
pub(super) fn direct(context: &Value) -> Option<Reason> {
    let child = s(context, "user_input").to_lowercase();
    if senior_requested(&child) {
        return Some(Reason::Requested);
    }
    let last = context["recent_delivered_dialogue"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .find(|r| r["role"] == "assistant");
    if last.is_some_and(|r| r["senior_teacher"] == true)
        && any(
            &child,
            &[
                "这一步还是",
                "刚才那一步",
                "刚才那个方法",
                "刚才这一步",
                "that step again",
                "still stuck on this step",
                "your last example",
            ],
        )
    {
        return Some(Reason::SeniorFollowup);
    }
    None
}

fn any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}
pub(super) fn senior_requested(text: &str) -> bool {
    let text = text.to_lowercase();
    any(
        &text,
        &[
            "请高级老师",
            "请高阶老师",
            "想请高级老师",
            "找高级老师",
            "换高级老师",
            "换个老师",
            "换一位老师",
            "找另一位老师",
            "请另一位老师",
            "ask the senior teacher",
            "ask a senior teacher",
            "another teacher please",
            "ask another teacher",
        ],
    ) && !any(
        &text,
        &["不想", "不用", "不要", "don't", "do not", "no need"],
    )
}
fn grams(text: &str) -> HashSet<(char, char)> {
    let letters: Vec<_> = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect();
    letters.windows(2).map(|w| (w[0], w[1])).collect()
}
fn repeats(left: &str, right: &str) -> bool {
    let a = grams(left);
    let b = grams(right);
    a.len().min(b.len()) >= 4 && a.intersection(&b).count() * 4 >= a.union(&b).count() * 3
}
fn questions(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(['。', '！', '!', '.', '？', '?', '\n'])
        .map(str::trim)
        .filter(|part| part.ends_with(['?', '？']))
}

pub(super) fn review(context: &Value, reply: &Value) -> Option<Reason> {
    let child = s(context, "user_input").to_lowercase();
    let answer = s(reply, "reply_text").to_lowercase();
    let paused = any(
        &child,
        &[
            "先停一下",
            "先歇一会",
            "先休息一下",
            "不想继续",
            "别再讲",
            "不想做了",
            "let's stop",
            "let’s stop",
            "i want to stop",
            "take a break",
        ],
    );
    let asks = questions(&answer).count();
    let instructions = any(
        &answer,
        &[
            "第一步",
            "首先",
            "接下来请",
            "你试着",
            "请继续",
            "先把",
            "first,",
            "step 1",
            "try doing",
            "start by",
        ],
    );
    if paused
        && (instructions || asks > 0)
        && !any(
            &answer,
            &[
                "等你",
                "等你想",
                "想继续时",
                "以后再",
                "when you're ready",
                "when you feel ready",
                "when you’re ready",
            ],
        )
    {
        return Some(Reason::PauseIgnored);
    }
    let one = any(
        &child,
        &[
            "一个提示",
            "一次只",
            "一步就好",
            "一步一步",
            "one hint",
            "one step",
            "single hint",
        ],
    );
    if one
        && (asks > 1
            || any(
                &answer,
                &["第二步", "step 2", "second,", "其次", "2. ", "2）", "2、"],
            ))
    {
        return Some(Reason::TooManySteps);
    }
    let correction = any(
        &child,
        &[
            "不是",
            "不叫",
            "说反",
            "你搞错",
            "认错",
            "说错",
            "i meant",
            "not the",
            "not a",
            "instead of",
            "i said",
            "misunderstood",
        ],
    );
    static REJECTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)(?:不是|不叫|not the |not a )[“「"]?([\p{L}\p{N} ]{1,20}?)[”」"]?(?:[，,。！!]|而是|是叫|是)"#).unwrap()
    });
    if correction {
        for cap in REJECTED.captures_iter(&child) {
            let old = cap[1].trim();
            if old.chars().count() >= 2
                && answer.contains(old)
                && !any(
                    &answer,
                    &[
                        "不是",
                        "不叫",
                        "并非",
                        "而非",
                        "原来",
                        "not ",
                        "used to",
                        "previously",
                        "instead of",
                    ],
                )
            {
                return Some(Reason::WrongCorrection);
            }
        }
    }
    let planned = any(
        &child,
        &[
            "我还没",
            "我没试",
            "还没有试",
            "还没动手",
            "只是猜",
            "只是计划",
            "haven't tried",
            "haven’t tried",
            "only a plan",
            "just a guess",
            "not yet tried",
        ],
    );
    if planned
        && any(
            &answer,
            &[
                "你已经成功",
                "你已经完成",
                "你验证了",
                "你成功地",
                "you have proved",
                "you already finished",
                "you proved",
                "you successfully tested",
            ],
        )
    {
        return Some(Reason::PlanAsFact);
    }
    let repair = correction
        || any(
            &child,
            &[
                "已经说",
                "刚说",
                "说过了",
                "说几遍",
                "说三遍",
                "问过",
                "又问",
                "没听懂",
                "还是没懂",
                "烦",
                "急死",
                "生气",
                "frustrat",
                "already told",
                "already said",
                "keep asking",
                "i'm upset",
                "still don't understand",
            ],
        );
    let history = context["recent_delivered_dialogue"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter(|t| t["role"] == "assistant")
        .take(3)
        .map(|t| {
            if t["text_reference"] == "task.last_delivered_hint" {
                s(&context["task"], "last_delivered_hint")
            } else {
                s(t, "text")
            }
        });
    let previous: Vec<_> = history.collect();
    if repair
        && previous.iter().any(|past| {
            repeats(past, &answer)
                || questions(past).any(|p| questions(&answer).any(|q| repeats(p, q)))
        })
    {
        return Some(Reason::RepeatedQuestion);
    }
    let unclear = any(
        &answer,
        &[
            "没听懂",
            "不太明白",
            "不确定你指",
            "重新描述",
            "再描述一遍",
            "再说一遍",
            "don't understand what",
            "not sure what you mean",
            "describe it again",
            "repeat that",
        ],
    );
    let clarified_before = previous
        .first()
        .is_some_and(|t| questions(t).next().is_some());
    if (unclear && (repair || clarified_before))
        || (reply["needs_clarification"] == true && repair && clarified_before)
    {
        return Some(Reason::StillUnclear);
    }
    None
}
