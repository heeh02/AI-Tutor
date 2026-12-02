use super::*;

impl TeachingCall<'_> {
    pub(super) async fn deliver_recall(
        &self,
        mut answer: Value,
        draft: &Value,
        sender: &mpsc::Sender<TutorSegment>,
        trace: &mut Value,
        local: bool,
    ) -> CandidateResult {
        // A fact question cannot create a task, a grade, a scene action, or a memory.
        // A different sentence may introduce another title or assert a plan already happened.
        let supplied = !crate::context::supported_recall_wording(self.request, draft, &answer);
        if !supplied {
            answer["reply_text"] = draft["reply_text"].clone();
        }
        let mut rendering = json!({});
        let valid = deepseek_client::complete_recall_reply(
            &answer.to_string(),
            self.request,
            self.generation,
            sender,
            &mut self.cancellation.clone(),
            &mut rendering,
        )
        .await
        .map_err(|e| Failure::from_error(e, Failure::InvalidOutput))?;
        // The senior's original HTTP proof and returned model must survive local rendering.
        if local {
            *trace = rendering;
        }
        trace["sourced_recall"] = json!(supplied);
        Ok(valid)
    }

    pub(super) async fn reviewed_candidate(
        &self,
        selected: Selection,
        fallback: bool,
        sender: mpsc::Sender<TutorSegment>,
        trace: &mut Value,
        referral: Option<quality::Reason>,
        observation: Option<&super::super::omni::OmniTeachingObservation>,
    ) -> CandidateResult {
        let answer = (selected != Selection::Omni)
            .then(|| crate::context::verified_recall_answer(self.request))
            .flatten();
        let Some(answer) = answer else {
            return self
                .candidate(selected, fallback, sender, trace, referral, observation)
                .await;
        };
        // For a remote historical-fact request, keep every raw segment private until
        // the final record and its actual provider proof have validated. The normal
        // relay still checks the permission lease/cancellation on each visible segment.
        let (pending, mut receiver) = mpsc::channel(1);
        let model = self.candidate(selected, fallback, pending, trace, referral, observation);
        let (draft, ()) = tokio::join!(model, async { while receiver.recv().await.is_some() {} });
        let draft = draft?;
        self.check_current(fallback)?;
        self.deliver_recall(answer, draft.reply(), &sender, trace, false)
            .await
    }
}
