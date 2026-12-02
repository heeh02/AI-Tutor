//! Read-only, owner-scoped conversation pages. This is a UI history projection,
//! never a replacement for the live teaching-context window.
use super::*;
#[path = "recap_correction.rs"]
mod recap_correction;
#[path = "recap_name.rs"]
mod recap_name;

fn reported_action(words: &str) -> bool {
    use std::sync::LazyLock;
    static ACTION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
        r"(?ix)(?:我(?:们)?(?:刚刚|刚才|明明|实际|已经|只|还|先)*(?:折好|写好|写下|贴好|选好|录好|试过|试了|发现|观察到|看见|看到|画了|折了|放了|走了|量了|用了|圈了|数完|练了|录了|拍了)|",
        r"我(?:们)?(?:刚刚|刚才|明明|实际|已经|只|还|先)*(?:把|用|在|给).{1,32}(?:了|过|好)|",
        r"我(?:已(?:经)?|刚才|刚刚)(?:说出|说那句|说了[“「])|",
        r"\b(?:i|we)\s+(?:just\s+|actually\s+|already\s+)?(?:tried|drew|wrote|folded|saw|noticed|found|made|looked|checked|recorded|counted|measured|added|finished|cut|used|put|tested)\b)"
    )).unwrap()
    });
    ACTION.is_match(words)
        && ![
            "想把",
            "打算",
            "准备",
            "我猜",
            "也许",
            "是不是",
            "有没有",
            "如果",
            "要是",
            "还没",
            "还没有",
            "haven't",
            "haven’t",
            "didn't",
            "didn’t",
        ]
        .iter()
        .any(|p| words.contains(p))
}

impl Store {
    pub(crate) fn active_learner_quotes(&self, lid: &str, sid: &str) -> Result<Vec<Value>> {
        self.learner_quotes_at(lid, sid, None)
    }

    fn learner_quotes_at(&self, lid: &str, sid: &str, cutoff: Option<&str>) -> Result<Vec<Value>> {
        self.rows(
            "SELECT e.event_id,m.version AS event_version,t.content AS words
             FROM tutor_context_delivered_turns t
             JOIN json_each(t.evidence) j JOIN events e ON e.event_id=j.value
                 AND e.learner_id=t.learner_id AND e.session_id=t.session_id
             JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id
                 AND m.session_id=e.session_id AND m.namespace=?3 AND m.status='active'
             LEFT JOIN submission_receipts_v2 r ON r.event_id=e.event_id AND r.turn_id=t.turn_id
                 AND r.namespace=m.namespace AND r.learner_id=e.learner_id AND r.session_id=e.session_id
             WHERE t.role='user' AND t.learner_id=?1 AND t.session_id=?2
                 AND m.kind='learner_statement' AND m.version=COALESCE(r.event_version,1)
                 AND (r.request_id IS NULL OR r.status='accepted') AND json_extract(e.content,'$.text')=t.content
                 AND length(t.content) BETWEEN 1 AND 600
             AND (?4 IS NULL OR EXISTS(SELECT 1 FROM events last WHERE last.event_id=?4 AND last.learner_id=e.learner_id
                     AND e.rowid<last.rowid AND julianday(e.created_at)>=julianday(last.created_at,'-180 days')))
             ORDER BY e.rowid DESC LIMIT 32",
            params![lid, sid, self.namespace, cutoff],
        )
    }

    // Read from current source versions so past activities gain the recap as
    // well. Withdrawing an original removes its quote on the next read.
    pub(crate) fn activity_recap(&self, lid: &str, sid: &str) -> Result<Value> {
        let quotes = self.active_learner_quotes(lid, sid)?;
        self.recap_from_quotes(lid, sid, &quotes)
    }

    pub(crate) fn recap_from_quotes(
        &self,
        lid: &str,
        sid: &str,
        quotes: &[Value],
    ) -> Result<Value> {
        let row = self
            .one(
                "SELECT state FROM sessions WHERE session_id=? AND learner_id=?",
                params![sid, lid],
            )?
            .ok_or_else(|| anyhow::anyhow!("活动不存在或不属于当前档案"))?;
        let state: Value = serde_json::from_str(s(&row, "state"))?;
        let mut project = None;
        let mut team = None;
        let mut prior = None;
        for quote in quotes.iter().rev() {
            recap_correction::apply(&mut project, quote, prior, "project", sid, 0);
            recap_correction::apply(&mut team, quote, prior, "team", sid, 0);
            prior = Some(quote);
        }
        let mut items: Vec<_> = project.or(team).into_iter().collect();
        items.extend(Self::progress_items(quotes, &state));
        Ok(
            json!({"items":items,"session_id":sid,"learner_id":lid,"basis":"learner_original_words"}),
        )
    }

    fn progress_items(quotes: &[Value], state: &Value) -> Vec<Value> {
        let mut items = Vec::new();
        let plans = [
            "下一次",
            "下一步",
            "我下次想",
            "明天我",
            "我想明天",
            "next i",
            "next, i",
            "next step",
            "i want to try",
            "下次",
            "我打算",
            "我计划",
            "我的计划",
            "我准备",
            "next time",
            "i plan to ",
            "my plan is ",
            "i'm planning ",
            "i am planning ",
            "i will ",
        ];
        let tentative = [
            "我猜",
            "我觉得可能",
            "假如",
            "如果我",
            "能不能",
            "要不要",
            "?",
            "？",
            "maybe",
            "i guess",
            "i think",
            "might",
            "猜想",
            "不确定",
            "what if",
            "i wonder",
        ];
        let contains = |text: &str, patterns: &[&str]| patterns.iter().any(|p| text.contains(p));
        for (label, field) in [("reported", "reported_result"), ("planned", "pending_step")] {
            let evidence = strings(&state["field_evidence"][field]["source_event_ids"]);
            let selected = quotes.iter().find_map(|q| {
                let words = s(q, "words");
                let matches = |phrase: &str| {
                    let lower = phrase.to_lowercase();
                    if contains(&lower, &tentative) {
                        return false;
                    }
                    if label == "reported" {
                        return reported_action(&lower) && !contains(&lower, &plans);
                    }
                    contains(&lower, &plans)
                        && !["下次再慢慢试", "再说下一步", "问你下一步", "下一步是什么"]
                            .iter()
                            .any(|p| lower.contains(p))
                };
                let detail = words
                    .split_inclusive(['。', '.', '!', '！', '?', '？', ';', '；'])
                    .find_map(|sentence| {
                        if matches(sentence) {
                            Some(sentence)
                        } else {
                            sentence
                                .split_inclusive(['，', ','])
                                .find(|part| matches(part))
                        }
                    });
                let exact = evidence.iter().any(|id| id == s(q, "event_id"))
                    && s(state, field).trim() == words.trim()
                    && !contains(&words.to_lowercase(), &tentative);
                detail
                    .or_else(|| exact.then_some(words))
                    .map(|detail| (q, detail.trim().trim_end_matches(['，', ',', '；', ';'])))
            });
            if let Some((q, detail)) = selected {
                items.push(json!({"kind":label,"text":q["words"],"detail":detail,"source_event_id":q["event_id"],"source_version":q["event_version"]}));
            }
        }
        items
    }

    /// At most four source-backed facts from the current activity and four explicitly
    /// selected predecessors. Newer valid declarations win in each category independently.
    pub(crate) fn selected_recall_items(
        &self,
        lid: &str,
        current_eid: &str,
        depths: &std::collections::HashMap<String, usize>,
    ) -> Result<Vec<Value>> {
        let mut sessions: Vec<_> = depths.iter().filter(|(_, d)| **d <= 4).collect();
        sessions.sort_by_key(|(_, depth)| std::cmp::Reverse(**depth));
        let (mut project, mut team, mut report, mut plan) = (None, None, None, None);
        for (sid, depth) in sessions {
            let quotes = self.learner_quotes_at(lid, sid, Some(current_eid))?;
            let mut prior = None;
            for quote in quotes.iter().rev() {
                recap_correction::apply(&mut project, quote, prior, "project", sid, *depth);
                recap_correction::apply(&mut team, quote, prior, "team", sid, *depth);
                prior = Some(quote);
            }
            for mut item in Self::progress_items(&quotes, &Value::Null) {
                item["session_id"] = json!(sid);
                item["ancestor_depth"] = json!(depth);
                if item["kind"] == "reported" {
                    report = Some(item);
                } else {
                    plan = Some(item);
                }
            }
        }
        Ok([project, team, report, plan]
            .into_iter()
            .flatten()
            .collect())
    }

    pub fn turn_history_page(
        &self,
        lid: &str,
        sid: &str,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Value> {
        ensure!((1..=50).contains(&limit), "历史页大小必须为1至50");
        ensure!(before.is_none_or(|cursor| cursor > 0), "历史游标无效");
        ensure!(self.one(
            "SELECT s.session_id FROM sessions s JOIN learners l ON l.learner_id=s.learner_id WHERE s.session_id=? AND s.learner_id=?",
            params![sid, lid],
        )?.is_some(), "活动不存在或不属于当前档案");
        let projection = "SELECT t.rowid AS history_cursor,t.turn_id,t.role,t.content,t.status,t.created_at,CASE WHEN d.request_id IS NOT NULL THEN 'segments' END AS delivery_mode,d.phase AS stream_phase FROM turns t JOIN sessions s ON s.session_id=t.session_id AND s.learner_id=t.learner_id LEFT JOIN tutor_streams d ON d.turn_id=t.turn_id WHERE t.session_id=? AND t.learner_id=?";
        let mut rows = match before {
            Some(cursor) => self.rows(
                &format!("{projection} AND t.rowid<? ORDER BY t.rowid DESC LIMIT ?"),
                params![sid, lid, cursor, (limit + 1) as i64],
            )?,
            None => self.rows(
                &format!("{projection} ORDER BY t.rowid DESC LIMIT ?"),
                params![sid, lid, (limit + 1) as i64],
            )?,
        };
        let more = rows.len() > limit;
        rows.truncate(limit);
        let next_before = more
            .then(|| rows.last().and_then(|row| row["history_cursor"].as_i64()))
            .flatten();
        for row in &mut rows {
            row.as_object_mut().unwrap().remove("history_cursor");
            if row["delivery_mode"].is_null() {
                row.as_object_mut().unwrap().remove("delivery_mode");
                row.as_object_mut().unwrap().remove("stream_phase");
            }
        }
        rows.reverse();
        let recap = self.activity_recap(lid, sid)?;
        Ok(
            json!({"learner_id":lid,"session_id":sid,"items":rows,"next_before":next_before,"recap":recap}),
        )
    }
}
