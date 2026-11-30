/// A gallery activity's domain. The server assigns a separate ID to each activity instance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ActivityKind {
    Story,
    Curiosity,
    Play,
    Feelings,
}

impl ActivityKind {
    pub const fn id(self) -> &'static str {
        match self {
            Self::Story => "story",
            Self::Curiosity => "curiosity",
            Self::Play => "play",
            Self::Feelings => "feelings",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        ACTIVITIES
            .iter()
            .map(|activity| activity.kind)
            .find(|kind| kind.id() == id)
    }

    pub const fn metadata(self) -> &'static CompanionActivity {
        match self {
            Self::Story => &STORY,
            Self::Curiosity => &CURIOSITY,
            Self::Play => &PLAY,
            Self::Feelings => &FEELINGS,
        }
    }
}

pub struct CompanionActivity {
    pub kind: ActivityKind,
    pub icon: &'static str,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub description_zh: &'static str,
    pub description_en: &'static str,
    pub prompt_zh: &'static str,
    pub prompt_en: &'static str,
}

impl CompanionActivity {
    pub fn title(&self, english: bool) -> &'static str {
        if english {
            self.title_en
        } else {
            self.title_zh
        }
    }

    pub fn description(&self, english: bool) -> &'static str {
        if english {
            self.description_en
        } else {
            self.description_zh
        }
    }

    /// Application-authored guidance for the tutor, kept separate from the child's draft.
    pub fn prompt(&self, english: bool) -> &'static str {
        if english {
            self.prompt_en
        } else {
            self.prompt_zh
        }
    }
}

const STORY: CompanionActivity = CompanionActivity {
    kind: ActivityKind::Story,
    icon: "book",
    title_zh: "互动故事",
    title_en: "Interactive stories",
    description_zh: "原创故事与情节选择",
    description_en: "Original stories with choices",
    prompt_zh: "和孩子一起编故事。先介绍一个有趣、让人安心的主角和场景，每次讲一小段，再邀请孩子选择接下来会发生什么。",
    prompt_en: "Create a story with the child. Introduce a fun, friendly character and setting. Tell one short part at a time, then invite the child to choose what happens next.",
};

const CURIOSITY: CompanionActivity = CompanionActivity {
    kind: ActivityKind::Curiosity,
    icon: "light",
    title_zh: "问为什么",
    title_en: "Ask why",
    description_zh: "学习、自然、宇宙与日常生活",
    description_en: "Learning, nature, space and everyday life",
    prompt_zh: "邀请孩子提出一个“为什么”，一起用生活中的例子寻找解释。如果孩子想听一个例子，可以从月亮为什么看起来会跟着人走开始。",
    prompt_en: "Invite the child to ask a why question and explore it together using an everyday example. If they would like a starting point, try why the moon seems to follow us as we walk.",
};

const PLAY: CompanionActivity = CompanionActivity {
    kind: ActivityKind::Play,
    icon: "palette",
    title_zh: "一起玩",
    title_en: "Play together",
    description_zh: "绘画、手工与语言游戏",
    description_en: "Drawing, crafts and word games",
    prompt_zh: "邀请孩子选一个小创作或英语猜词游戏。如果需要动手制作，先问身边有哪些安全的材料。每次陪孩子完成一个简单步骤。",
    prompt_en: "Invite the child to choose a creative project or an English guessing game. For a hands-on project, first ask what safe materials are nearby. Work together one simple step at a time.",
};

const FEELINGS: CompanionActivity = CompanionActivity {
    kind: ActivityKind::Feelings,
    icon: "heart",
    title_zh: "情绪表达",
    title_en: "Feelings and experiences",
    description_zh: "分享经历与感受",
    description_en: "Talk about experiences and feelings",
    prompt_zh: "邀请孩子聊聊今天想分享的一件事，留时间听孩子说完发生了什么、当时有什么感受，再问孩子希望怎样得到陪伴。",
    prompt_en: "Invite the child to share something from their day. Give them time to describe what happened and how they felt. Ask what kind of support they would like.",
};

pub const ACTIVITIES: [&CompanionActivity; 4] = [&STORY, &CURIOSITY, &PLAY, &FEELINGS];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_gallery_kind_has_one_stable_id_and_bilingual_guidance() {
        let expected = [
            (ActivityKind::Story, "story"),
            (ActivityKind::Curiosity, "curiosity"),
            (ActivityKind::Play, "play"),
            (ActivityKind::Feelings, "feelings"),
        ];
        assert_eq!(ACTIVITIES.len(), expected.len());
        for (kind, id) in expected {
            assert_eq!(kind.id(), id);
            assert_eq!(ActivityKind::from_id(id), Some(kind));
            let activity = kind.metadata();
            assert_eq!(activity.kind, kind);
            for en in [false, true] {
                assert!(!activity.title(en).is_empty());
                assert!(!activity.description(en).is_empty());
                assert!(!activity.prompt(en).is_empty());
            }
            assert!(!activity.prompt(false).contains("小车"));
            assert!(!activity.prompt(false).contains("模块"));
        }
    }

    #[test]
    fn unknown_ids_instance_ids_and_display_text_cannot_select_a_kind() {
        for id in [
            "",
            "Story",
            "story ",
            "story-session-12",
            "unlisted",
            "让小鲸鱼去找月亮",
        ] {
            assert_eq!(ActivityKind::from_id(id), None);
        }
        for activity in ACTIVITIES {
            for en in [false, true] {
                assert_eq!(ActivityKind::from_id(activity.title(en)), None);
                assert_eq!(ActivityKind::from_id(activity.prompt(en)), None);
            }
        }
    }
}
