use crate::recording_draft::{ReviewKind, MAX_DRAFT_CHARS};
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct RecordingReviewProps {
    pub transcript: Option<String>,
    pub submission: Option<String>,
    pub draft: String,
    pub ui_language: String,
    pub enabled: bool,
    pub on_edit: Callback<String>,
    pub on_confirm: Callback<()>,
    pub on_rerecord: Callback<()>,
    pub on_adopt: Callback<(ReviewKind, bool)>,
    pub on_dismiss: Callback<ReviewKind>,
}

impl RecordingReviewProps {
    fn label(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.ui_language == "en" {
            en
        } else {
            zh
        }
    }

    fn adopt_buttons(&self, kind: ReviewKind, disabled: bool) -> Html {
        html! {<>
            <button type="button" class="text-button" disabled={disabled}
                onclick={self.on_adopt.reform(move |_| (kind, false))}>
                {if self.draft.is_empty() {
                    self.label("放入草稿", "Use as draft")
                } else {
                    self.label("替换草稿", "Replace draft")
                }}
            </button>
            if !self.draft.is_empty() {
                <button type="button" class="text-button" disabled={disabled}
                    onclick={self.on_adopt.reform(move |_| (kind, true))}>
                    {self.label("追加到草稿", "Append to draft")}
                </button>
            }
        </>}
    }
}

#[function_component(RecordingReview)]
pub fn recording_review(props: &RecordingReviewProps) -> Html {
    let transcript = props.transcript.as_ref().map(|text| {
        let title = props.label("确认录音文字", "Review your recording");
        let too_long = text.chars().count() > MAX_DRAFT_CHARS;
        let disabled = !props.enabled || text.trim().is_empty() || too_long;
        html! {
            <section class="recording-review voice-confirm" aria-label={title}>
                <strong>{title}</strong>
                if !props.draft.is_empty() {
                    <p>{props.label("已有草稿", "Current draft")}</p>
                    <p class="recording-review-text">{&props.draft}</p>
                }
                <label class="recording-review-editor">
                    <span>{props.label("录音文字", "Recording text")}</span>
                    <textarea rows="3" value={text.clone()} disabled={!props.enabled}
                        oninput={props.on_edit.reform(|event: InputEvent| event.target_unchecked_into::<HtmlTextAreaElement>().value())}/>
                </label>
                if too_long {
                    <p role="status">{props.label("录音文字超过 4000 字，请先精简。", "Shorten the recording text to 4,000 characters or fewer.")}</p>
                }
                <div class="recording-review-actions">
                    if props.draft.is_empty() {
                        <button type="button" class="primary" disabled={disabled || props.submission.is_some()}
                            onclick={props.on_confirm.reform(|_| ())}>{props.label("确认并发送", "Confirm and send")}</button>
                    } else {
                        <button type="button" class="text-button"
                            onclick={props.on_dismiss.reform(|_| ReviewKind::Transcript)}>{props.label("保留原草稿", "Keep current draft")}</button>
                    }
                    {props.adopt_buttons(ReviewKind::Transcript, disabled)}
                    if props.enabled {
                        <button type="button" class="text-button"
                            onclick={props.on_rerecord.reform(|_| ())}>{props.label("重新录音", "Record again")}</button>
                    } else if props.draft.is_empty() {
                        <button type="button" class="text-button"
                            onclick={props.on_dismiss.reform(|_| ReviewKind::Transcript)}>{props.label("放弃这段录音文字", "Discard recording text")}</button>
                    }
                </div>
            </section>
        }
    });

    let submission = props.submission.as_ref().map(|text| {
        let title = props.label("发送结果待核对", "Check the previous send");
        html! {
            <section class="recording-review" aria-label={title}>
                <strong>{title}</strong>
                <p>{props.label("请在对话里核对这段文字是否已发送，再决定如何处理。", "Check the conversation to see whether this message arrived before deciding what to do with it.")}</p>
                <p class="recording-review-text">{text}</p>
                if props.transcript.is_none() && !props.draft.is_empty() && &props.draft != text {
                    <p>{props.label("已有草稿", "Current draft")}</p>
                    <p class="recording-review-text">{&props.draft}</p>
                }
                <div class="recording-review-actions">
                    {props.adopt_buttons(ReviewKind::Submission, !props.enabled)}
                    <button type="button" class="text-button"
                        onclick={props.on_dismiss.reform(|_| ReviewKind::Submission)}>{props.label("已核对对话", "I checked the conversation")}</button>
                </div>
            </section>
        }
    });

    html! {<>{transcript.unwrap_or_default()}{submission.unwrap_or_default()}</>}
}
