use crate::recording_draft::{ReceiptState, ReviewKind, MAX_DRAFT_CHARS};
use web_sys::HtmlTextAreaElement;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct RecordingReviewProps {
    pub transcript: Option<String>,
    #[prop_or_default]
    pub original: Option<String>,
    #[prop_or_default]
    pub receipt_state: ReceiptState,
    #[prop_or_default]
    pub displaced: Option<String>,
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
            <button type="button" class="text-button" data-recording-action="replace"
                disabled={disabled || (self.displaced.is_some() && !self.draft.is_empty() && kind != ReviewKind::Replaced)}
                onclick={self.on_adopt.reform(move |_| (kind, false))}>
                {if self.draft.is_empty() {
                    self.label("放入草稿", "Use as draft")
                } else {
                    self.label("替换草稿", "Replace draft")
                }}
            </button>
            if !self.draft.is_empty() {
                <button type="button" class="text-button" data-recording-action="append" disabled={disabled}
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
            <section class="recording-review voice-confirm" data-recording-review="transcript" aria-label={title}>
                <strong>{title}</strong>
                if !props.draft.is_empty() {
                    <p>{props.label("已有草稿", "Current draft")}</p>
                    <p class="recording-review-text">{&props.draft}</p>
                }
                <label class="recording-review-editor">
                    <span>{props.label("录音文字", "Recording text")}</span>
                    <textarea rows="3" data-recording-editor="true" value={text.clone()} disabled={!props.enabled}
                        oninput={props.on_edit.reform(|event: InputEvent| event.target_unchecked_into::<HtmlTextAreaElement>().value())}/>
                </label>
                if let Some(original) = &props.original {
                    <details class="recording-review-original">
                        <summary>{props.label("查看识别原文", "See original transcript")}</summary>
                        <p data-recording-original="true" class="recording-review-text">{original}</p>
                    </details>
                }
                if props.receipt_state != ReceiptState::Verified {
                    <p role="status">{match props.receipt_state {
                        ReceiptState::Expired => props.label("这次录音已过期。请重新录音，或核对后放入草稿按文字发送。", "This recording has expired. Record again, or review the words and use them as a text draft."),
                        ReceiptState::Unsupported => props.label("当前服务无法核验录音来源。可核对后放入文字草稿。", "This version cannot verify recording sources. You can review the words and use them as a text draft."),
                        ReceiptState::Unverified => props.label("未收到可核验的录音凭据。请重录，或核对后放入文字草稿。", "The recording could not be verified. Record again, or review the words and use them as a text draft."),
                        ReceiptState::Carried => props.label("这段文字来自之前的活动。请核对后放入当前草稿。", "These words were carried over from a previous activity. Review them before using them as a draft."),
                        ReceiptState::Verified => "",
                    }}</p>
                }
                if text.trim().is_empty() {
                    <p role="status">{props.label("请填写希望发送的文字，或重新录音。", "Enter the words you want to send, or record again.")}</p>
                }
                if too_long {
                    <p role="status">{props.label("录音文字超过 4000 字，请先精简。", "Shorten the recording text to 4,000 characters or fewer.")}</p>
                }
                <div class="recording-review-actions">
                    if props.draft.is_empty() && props.receipt_state == ReceiptState::Verified {
                        <button type="button" class="primary" data-recording-action="confirm" disabled={disabled || props.submission.is_some()}
                            onclick={props.on_confirm.reform(|_| ())}>{props.label("确认并发送", "Confirm and send")}</button>
                    } else if !props.draft.is_empty() {
                        <button type="button" class="text-button" data-recording-action="keep"
                            onclick={props.on_dismiss.reform(|_| ReviewKind::Transcript)}>{props.label("保留原草稿", "Keep current draft")}</button>
                    }
                    {props.adopt_buttons(ReviewKind::Transcript, disabled)}
                    if props.enabled {
                        <button type="button" class="text-button" data-recording-action="rerecord"
                            onclick={props.on_rerecord.reform(|_| ())}>{props.label("重新录音", "Record again")}</button>
                    }
                    if props.draft.is_empty() {
                        <button type="button" class="text-button" data-recording-action="discard"
                            onclick={props.on_dismiss.reform(|_| ReviewKind::Transcript)}>{props.label("放弃这段录音文字", "Discard recording text")}</button>
                    }
                </div>
            </section>
        }
    });

    let submission = props.submission.as_ref().map(|text| {
        let title = props.label("未提交的文字", "Unsubmitted text");
        html! {
            <section class="recording-review" data-recording-review="unsent" aria-label={title}>
                <strong>{title}</strong>
                <p>{props.label("这份文字没有进入对话。你可以把它放回草稿，或放弃这份备份。", "These words were not added to the conversation. You can return them to your draft or discard this backup.")}</p>
                <p class="recording-review-text">{text}</p>
                if props.transcript.is_none() && !props.draft.is_empty() && &props.draft != text {
                    <p>{props.label("已有草稿", "Current draft")}</p>
                    <p class="recording-review-text">{&props.draft}</p>
                }
                <div class="recording-review-actions">
                    {props.adopt_buttons(ReviewKind::Submission, !props.enabled)}
                    <button type="button" class="text-button" data-recording-action="discard-unsent"
                        onclick={props.on_dismiss.reform(|_| ReviewKind::Submission)}>{if props.draft.is_empty() {
                            props.label("放弃这份备份", "Discard this backup")
                        } else {
                            props.label("保留当前草稿并放弃备份", "Keep current draft and discard backup")
                        }}</button>
                </div>
            </section>
        }
    });

    let displaced = props.displaced.as_ref().map(|text| {
        let title=props.label("之前的草稿", "Previous draft");
        html!{
            <details class="recording-review" data-recording-review="replaced">
                <summary>{title}</summary>
                <p class="recording-review-text">{text}</p>
                <div class="recording-review-actions">
                    <button type="button" class="text-button" data-recording-action="restore" disabled={!props.enabled}
                        onclick={props.on_adopt.reform(|_| (ReviewKind::Replaced,false))}>
                        {props.label("恢复这份草稿", "Restore this draft")}
                    </button>
                    <button type="button" class="text-button" data-recording-action="dismiss-backup"
                        onclick={props.on_dismiss.reform(|_| ReviewKind::Replaced)}>
                        {props.label("放弃这份备份", "Discard this backup")}
                    </button>
                </div>
            </details>
        }
    });
    html! {<>{transcript.unwrap_or_default()}{submission.unwrap_or_default()}{displaced.unwrap_or_default()}</>}
}
