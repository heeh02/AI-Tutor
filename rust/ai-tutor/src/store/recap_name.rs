//! Recognize the learner's explicit naming act. A mention, setting or character is not a title.
use regex::Regex;
use std::sync::LazyLock;

static MARKER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
    r"(?ix)(?:",
    r"(?:作品(?:的?(?:名字|名称))?|队名|小实验|(?:故事|曲子|画作|日记|项目|小组)(?:的?(?:名字|名称|标题)))\s*(?:现在|正式|就)?\s*(?:叫做|叫作|叫|是|为)|",
    r"(?:起|取)(?:一?个)?名(?:字)?(?:[，,、]\s*)?(?:就)?(?:叫|为)|",
    r"(?:作品|故事|它)(?:现在|正式)?(?:改名为|改叫|改名叫|更名为)|(?:改名为|改名叫|改叫)|",
    r"(?:现在正式叫|现在叫|就叫它|我想叫它|我叫它|我把它叫做|(?:作品|故事|曲子)取名为|名字就叫|名字是)|",
    r"\b(?:i(?:'m|’m|\s+am)|we(?:'re|’re|\s+are))\s+(?:calling|naming)\s+(?:it|(?:my|our|the)\s+(?:project|drawing|story|song|team|book|ferry))\s+|",
    r"\b(?:let['’]s\s+call|i\s+(?:call|called|named|renamed)|we\s+(?:call|called|named|renamed))\s+(?:it|(?:my|our|the)\s+(?:project|drawing|story|song|team|book|ferry))\s+|",
    r"\b(?:my|our|the)\s+(?:project|drawing|story|song|team|book|ferry)(?:['’]s\s+name\s+is|\s+is\s+(?:now\s+)?(?:called|named))\s+",
    r")"
)).unwrap()
});
static END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?i)[。！？!?,，；;：:\n.“”「」《》\"<>]|(?:吧|呀|啦|哦|呢)(?:$|[，。！？!,?])|\s+(?:because|but|and|instead\s+of)\b"#
).unwrap()
});

pub(super) fn declaration<'a>(
    words: &'a str,
    wanted: &str,
) -> Option<(&'static str, Option<&'a str>)> {
    let mut latest = None;
    for marker in MARKER.find_iter(words) {
        let before = &words[..marker.start()];
        let clause = before
            .rsplit(['，', ',', '。', '.', '！', '!', '？', '?', '；', ';'])
            .next()
            .unwrap_or("")
            .to_lowercase();
        if [
            "如果",
            "假如",
            "要不要",
            "能不能",
            "还没",
            "还没想好",
            "不要",
            "不想",
            "没说",
            "角色",
            "主角",
            "收件人",
            "第二架",
            "2号机",
            "车站",
            "起点",
            "终点",
            "这盆",
            "那盆",
            "第一站",
            "第二站",
            "同学",
            "老师的",
            "弟弟",
            "妹妹",
            "小伙伴",
            "人物",
            "邮递员",
            "maybe",
            "what if",
            "what did",
            "what was",
            "should we",
            "if we",
            "not sure",
            "character",
        ]
        .iter()
        .any(|word| clause.contains(word))
        {
            continue;
        }
        if matches!(marker.as_str(), "名字是" | "名字就叫")
            && !clause.trim().is_empty()
            && !["作品", "故事", "项目", "画", "曲子", "实验", "它的"]
                .iter()
                .any(|noun| clause.contains(noun))
        {
            continue;
        }
        if matches!(marker.as_str(), "改名为" | "改名叫" | "改叫")
            && ![
                "作品", "故事", "项目", "画", "曲子", "实验", "它", "不叫", "原名",
            ]
            .iter()
            .any(|noun| before.contains(noun))
        {
            continue;
        }
        let mut rest = words[marker.end()..].trim_start();
        if marker.as_str().to_ascii_lowercase().contains("renamed") {
            let lower = rest.to_ascii_lowercase();
            if lower.starts_with("from ") {
                let Some(split) = lower.find(" to ") else {
                    continue;
                };
                rest = rest[split + 4..].trim_start();
            } else if lower.starts_with("to ") {
                rest = rest[3..].trim_start();
            }
        }
        let value = if let Some((start, end)) = [
            ('“', '”'),
            ('「', '」'),
            ('《', '》'),
            ('"', '"'),
            ('‘', '’'),
        ]
        .into_iter()
        .find(|(a, _)| rest.starts_with(*a))
        {
            let quoted = &rest[start.len_utf8()..];
            let Some((name, _)) = quoted.split_once(end) else {
                continue;
            };
            name.trim()
        } else {
            let name = &rest[..END.find(rest).map_or(rest.len(), |m| m.start())];
            name.trim()
                .trim_end_matches(['吧', '呀', '啦', '呢'])
                .trim()
        };
        let lower = value.to_lowercase();
        if value.is_empty()
            || value.chars().count() > 40
            || value.split_whitespace().count() > 7
            || [
                "什么",
                "啥",
                "哪个",
                "怎么",
                "哪一个",
                "一个名字",
                "新名字",
                "别的",
                "what",
                "which",
                "something",
                "maybe",
                "after ",
                "yesterday",
                "already",
                "last time",
                "before",
            ]
            .iter()
            .any(|p| lower.starts_with(p))
        {
            continue;
        }
        let subject = if marker.as_str().contains("队名")
            || marker.as_str().to_ascii_lowercase().contains("team")
        {
            "team"
        } else {
            "project"
        };
        if subject == wanted {
            latest = Some((subject, Some(value)));
        }
    }
    if latest.is_some() {
        return latest;
    }
    let lower = words.to_lowercase();
    if [
        "作品先不叫",
        "作品不再叫",
        "作品不叫",
        "这个名字作废",
        "撤回这个名字",
        "不再用这个作品名",
        "i take back the name",
        "we dropped the project name",
        "don't call our project",
        "don’t call our project",
    ]
    .iter()
    .any(|m| lower.contains(m))
        && wanted == "project"
        && !lower.contains(['?', '？'])
    {
        return Some(("project", None));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stated_titles_and_changes_are_distinct_from_topics_and_questions() {
        let mixed = "作品叫纸桥，队名叫海风队。";
        assert_eq!(
            declaration(mixed, "project"),
            Some(("project", Some("纸桥")))
        );
        assert_eq!(declaration(mixed, "team"), Some(("team", Some("海风队"))));
        for (sentence, expected) in [
            ("就叫它“花纹桥”吧。", "花纹桥"),
            ("主角叫豆豆，作品名字就叫云朵号！", "云朵号"),
            ("给作品起名叫微风站。", "微风站"),
            ("我的作品不叫纸桥了，它现在叫彩虹桥。", "彩虹桥"),
            ("作品不叫灰桥了，改叫蓝桥。", "蓝桥"),
            ("给书架起个名字，就叫“松果架”吧。", "松果架"),
            ("我想叫它纸桥。", "纸桥"),
            ("I'm naming my drawing berry pie.", "berry pie"),
            ("I'm calling it Moon Ferry. Can you help?", "Moon Ferry"),
            ("I renamed my story from One to Two.", "Two"),
        ] {
            assert_eq!(
                declaration(sentence, "project").and_then(|r| r.1),
                Some(expected),
                "{sentence}"
            );
        }
        for words in [
            "我想讲一个关于银纽扣的故事。",
            "I want to tell a mystery about a lost silver button!",
            "上次作品叫什么来着？",
            "主角叫小豆豆",
            "如果作品叫纸桥会怎样？",
            "给主角起名叫豆豆。",
            "第一站先叫榕树公园。",
            "我还没给作品起名叫青山。",
            "我的名字是小明。",
            "老师的名字是云朵。",
            "车站的名字是北门。",
            "What did we call it last time?",
            "I wonder what to name my drawing.",
        ] {
            assert_eq!(declaration(words, "project"), None, "{words}");
        }
        assert_eq!(
            declaration("这个名字作废。", "project"),
            Some(("project", None))
        );
    }
}
