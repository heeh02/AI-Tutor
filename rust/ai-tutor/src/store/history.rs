//! Read-only, owner-scoped conversation pages. This is a UI history projection,
//! never a replacement for the live teaching-context window.
use super::*;

impl Store {
    pub(crate) fn active_learner_quotes(&self, lid: &str, sid: &str) -> Result<Vec<Value>> {
        self.rows(
            "SELECT e.event_id,m.version AS event_version,t.content AS words
             FROM tutor_context_delivered_turns t
             JOIN json_each(t.evidence) j JOIN events e ON e.event_id=j.value
                 AND e.learner_id=t.learner_id AND e.session_id=t.session_id
             JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id
                 AND m.session_id=e.session_id AND m.namespace=?3 AND m.status='active'
             WHERE t.role='user' AND t.learner_id=?1 AND t.session_id=?2
                 AND m.kind='learner_statement' AND json_extract(e.content,'$.text')=t.content
                 AND length(t.content) BETWEEN 1 AND 600
             ORDER BY t.created_at DESC,t.turn_id DESC LIMIT 32",
            params![lid, sid, self.namespace],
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
        let mut items = Vec::new();
        let mut used = HashSet::new();
        let names = [
            "取名",
            "起名",
            "改名",
            "改叫",
            "现在叫",
            "现在正式叫",
            "现在名字",
            "不叫",
            "我想叫",
            "我叫它",
            "作品叫",
            "名字是",
            "named ",
            "call it ",
            "calling it ",
            "name is ",
            "renamed ",
            "now called",
        ];
        let observations = [
            "我刚才",
            "我试了",
            "我发现",
            "我看见",
            "我看到",
            "我观察到",
            "刚刚我",
            "已经折",
            "已经写",
            "i just ",
            "i tried ",
            "i saw ",
            "i noticed ",
            "i found ",
            "i drew ",
            "i wrote ",
            "i folded ",
        ];
        let plans = [
            "下一次",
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
            "what if",
            "i wonder",
        ];
        let recall_questions = [
            "叫什么",
            "叫什么来着",
            "还记得",
            "名字是什么",
            "what was",
            "what did",
            "do you remember",
            "what is the name",
            "what's the name",
        ];
        let contains = |text: &str, patterns: &[&str]| patterns.iter().any(|p| text.contains(p));
        for (label, field, patterns) in [
            ("project", "goal", names.as_slice()),
            ("reported", "reported_result", observations.as_slice()),
            ("planned", "pending_step", plans.as_slice()),
        ] {
            let evidence = strings(&state["field_evidence"][field]["source_event_ids"]);
            let matches = |q: &&Value| {
                let words = s(q, "words").to_lowercase();
                let marked = contains(&words, patterns);
                if label == "project" {
                    return marked && !contains(&words, &recall_questions);
                }
                let attributed = evidence.iter().any(|id| id == s(q, "event_id"));
                if label == "reported" {
                    return (attributed || marked)
                        && !contains(&words, &plans)
                        && !contains(&words, &tentative);
                }
                // A question or a tutor's suggestion cannot establish a plan.
                let exact_plan = attributed && s(&state, field).trim() == s(q, "words").trim();
                (exact_plan || marked) && !contains(&words, &tentative)
            };
            let selected = quotes
                .iter()
                .find(|q| !used.contains(s(q, "event_id")) && matches(q));
            if let Some(q) = selected {
                used.insert(s(q, "event_id").to_owned());
                items.push(
                    json!({"kind":label,"text":q["words"],"source_event_id":q["event_id"],
                    "source_version":q["event_version"]}),
                );
            }
        }
        Ok(
            json!({"items":items,"session_id":sid,"learner_id":lid,"basis":"learner_original_words"}),
        )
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
