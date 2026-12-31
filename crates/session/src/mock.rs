//! Explicit local sample data and deterministic mock services; these are not AI models.
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MockQuickItem {
    pub text: String,
    pub done: bool,
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MockWeather {
    pub city: String,
    pub condition: String,
    pub temp_c: i32,
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct MockCalendarEvent {
    pub title: String,
    pub time: String,
}
/// Demo records keep the full signed identifier. They never enter the
/// measured health or firmware streams.
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SampleNote {
    pub id: i64,
    pub title: String,
    pub body: String,
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SampleTask {
    pub id: i64,
    pub text: String,
    pub done: bool,
}
impl From<SampleTask> for MockQuickItem {
    fn from(task: SampleTask) -> Self {
        Self {
            text: task.text,
            done: task.done,
        }
    }
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SampleEvent {
    pub title: String,
    pub time: String,
    pub location: String,
}
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalSamples {
    pub weather: MockWeather,
    pub weather_icon: i32,
    pub calendar: Vec<SampleEvent>,
    pub notes: Vec<SampleNote>,
    pub quicklist: Vec<SampleTask>,
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_samples() -> LocalSamples {
    let calendar = [
        ("Design review", "10:00-11:00", "Meeting room A"),
        ("Lunch walk", "12:30-13:00", "Park"),
        ("Development meeting", "15:00-16:00", "Online"),
    ]
    .into_iter()
    .map(|(title, time, location)| SampleEvent {
        title: title.into(),
        time: time.into(),
        location: location.into(),
    })
    .collect();
    LocalSamples {
        weather: MockWeather {
            city: "Seoul".into(),
            condition: "Sunny".into(),
            temp_c: 22,
        },
        weather_icon: 1,
        calendar,
        notes: vec![SampleNote {
            id: 1,
            title: "Welcome".into(),
            body:
                "This is a sample note from EvenRealities. You can send it to the glasses screen."
                    .into(),
        }],
        quicklist: vec![
            SampleTask {
                id: 1,
                text: "Drink water".into(),
                done: false,
            },
            SampleTask {
                id: 2,
                text: "Bring an umbrella".into(),
                done: true,
            },
        ],
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn mock_translate(text: String, target_lang: String) -> String {
    let input = text.trim();
    if input.is_empty() {
        return String::new();
    }
    let normalized = input.trim_end_matches(['?', '.', '!']).to_lowercase();
    let lang = target_lang.to_lowercase();
    let value = match (lang.as_str(), normalized.as_str()) {
        ("en", "hello") => Some("Hello"),
        ("en", "thank you") => Some("Thank you"),
        ("en", "how is the weather today") => Some("How is the weather today?"),
        ("en", "what time is it now") => Some("What time is it now?"),
        ("en", "tell me today's schedule") => Some("Tell me today's schedule"),
        ("en", "restroom") => Some("Restroom"),
        ("en", "station") => Some("Station"),
        ("ja" | "jp", "hello") => Some("こんにちは"),
        ("ja" | "jp", "thank you") => Some("ありがとうございます"),
        ("ja" | "jp", "how is the weather today") => Some("今日の天気はどうですか"),
        ("ja" | "jp", "what time is it now") => Some("今何時ですか"),
        ("ja" | "jp", "tell me today's schedule") => Some("今日の予定を教えて"),
        ("ja" | "jp", "restroom") => Some("トイレ"),
        ("ja" | "jp", "station") => Some("駅"),
        ("zh" | "cn", "hello") => Some("你好"),
        ("zh" | "cn", "thank you") => Some("谢谢"),
        ("zh" | "cn", "how is the weather today") => Some("今天天气怎么样"),
        ("zh" | "cn", "restroom") => Some("洗手间"),
        _ => None,
    };
    if let Some(value) = value {
        return value.into();
    }
    let label = match lang.as_str() {
        "en" => "EN",
        "ja" | "jp" => "JA",
        "zh" | "cn" => "ZH",
        "ko" | "kr" => "KO",
        _ => &target_lang,
    };
    format!("[Mock {label}] {input}")
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn mock_transcribe_text(utterance: String) -> String {
    let input = utterance.trim();
    if input.is_empty() {
        "This is a transcription result.".into()
    } else {
        input.into()
    }
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn mock_conversate_summary(turns: Vec<String>) -> String {
    if turns.is_empty() {
        "No conversation yet.".into()
    } else {
        format!(
            "Conversation summary: {}",
            turns[turns.len().saturating_sub(3)..].join(" / ")
        )
    }
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn mock_quicklist_text(items: Vec<MockQuickItem>) -> String {
    if items.is_empty() {
        return "No tasks.".into();
    }
    items
        .into_iter()
        .map(|i| format!("{} {}", if i.done { "☑" } else { "☐" }, i.text))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .into()
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn mock_briefing_text(weather: MockWeather, events: Vec<MockCalendarEvent>) -> String {
    let mut text = format!(
        "{} {} {}°C\n",
        weather.city, weather.condition, weather.temp_c
    );
    if events.is_empty() {
        text.push_str("No events today.");
    } else {
        text.push_str(&format!("Today's events: {}\n", events.len()));
        for e in events {
            text.push_str(&format!("• {} {}\n", e.time, e.title));
        }
    }
    text
}
fn calendar_parts(ms: i64, offset: i32) -> (i64, i64, i64, i64) {
    let seconds = ms
        .saturating_add(i64::from(offset) * 60_000)
        .div_euclid(1000);
    let days = seconds.div_euclid(86400);
    let daytime = seconds.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (days, daytime, month, day)
}

pub(super) fn history_timestamp(seconds: i64, offset: i32) -> String {
    if seconds <= 0 {
        return String::new();
    }
    let (_, daytime, month, day) = calendar_parts(seconds.saturating_mul(1000), offset);
    format!(
        "{month:02}-{day:02} {:02}:{:02}",
        daytime / 3600,
        daytime % 3600 / 60
    )
}

fn date_parts(ms: i64, offset: i32) -> (String, String) {
    let (days, daytime, month, day) = calendar_parts(ms, offset);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    (
        format!("{:02}:{:02}", daytime / 3600, (daytime % 3600) / 60),
        format!(
            "{} {}, {}",
            months[(month - 1) as usize],
            day,
            weekdays[(days + 4).rem_euclid(7) as usize]
        ),
    )
}
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn mock_ai_answer(
    question: String,
    context: String,
    now_ms: i64,
    offset_minutes: i32,
) -> String {
    let q = question.trim();
    let lower = q.to_lowercase();
    let (time, today) = date_parts(now_ms, offset_minutes);
    if lower.contains("weather") {
        return "It is sunny and 22°C today. Low chance of rain. (Local mock AI)".into();
    }
    if lower.contains("time") {
        return format!("It is {time} now. (Local mock AI)");
    }
    if lower.contains("schedule") || lower.contains("calendar") {
        return format!(
            "Today ({today}) has 3 events: Design review, Lunch walk, Development meeting. (Local mock AI)"
        );
    }
    if lower.contains("translate") || lower.contains("translation") {
        return "Open the Translate (0x05) mini app for real-time translation. (Local mock AI)"
            .into();
    }
    if lower.contains("ring") || lower.contains("r1") || lower.contains("heart") {
        return "You can check heart rate, steps, SpO2, temperature, and HRV status from the R1 ring. (Local mock AI)".into();
    }
    if lower.contains("help") {
        return if context.trim().is_empty() {
            "You can use G2 settings, EvenHub screens, translation, notes, quicklist, teleprompter, and Even AI. (Local mock AI)".into()
        } else {
            context
        };
    }
    if q.is_empty() {
        return "How can I help? (Local mock AI)".into();
    }
    format!(
        "This is a local mock AI response to \"{q}\". It answers inside the app without a cloud account."
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_mock_formatting_and_local_answers() {
        let now = 1_734_508_800_000_i64;
        assert!(
            mock_ai_answer("How is the weather today".into(), "".into(), now, 0).contains("22°C")
        );
        assert!(
            mock_ai_answer("How to use translation".into(), "".into(), now, 0)
                .contains("Translate")
        );
        assert!(
            mock_ai_answer("What time is it now?".into(), "".into(), now, 0)
                .contains("It is 08:00 now.")
        );
        assert!(
            mock_ai_answer("What time is it now?".into(), "".into(), now, 540)
                .contains("It is 17:00 now.")
        );
        let local_time = mock_ai_answer(
            "what time is it now".into(),
            "".into(),
            1_797_563_045_000,
            330,
        );
        assert!(local_time.contains("08:34"));
        assert!(local_time.contains("(Local mock AI)"));
        for offset in [540, -300] {
            assert!(
                mock_ai_answer("Tell me today's schedule".into(), "".into(), now, offset)
                    .contains("Today (Dec 18, Wed)")
            );
        }
        assert_eq!(
            mock_transcribe_text("  ".into()),
            "This is a transcription result."
        );
        assert_eq!(mock_transcribe_text(" test ".into()), "test");
        assert_eq!(mock_conversate_summary(vec![]), "No conversation yet.");
        assert!(
            mock_conversate_summary(vec!["a".into(), "b".into(), "c".into()]).contains("b / c")
        );
        let samples = local_samples();
        assert!(!samples.notes.is_empty());
        assert!(!samples.quicklist.is_empty());
        let notes = [
            SampleNote {
                id: i64::MAX,
                title: "max".into(),
                body: "int64".into(),
            },
            SampleNote {
                id: i64::MIN,
                title: "min".into(),
                body: "int64".into(),
            },
        ];
        assert_eq!(
            notes.map(|item| item.id),
            [9_223_372_036_854_775_807, -9_223_372_036_854_775_808]
        );
        let big = SampleTask {
            id: 9_007_199_254_740_993,
            text: "Big".into(),
            done: true,
        };
        assert_eq!(big.id, 9_007_199_254_740_993);
        assert_eq!(mock_quicklist_text(vec![big.into()]), "☑ Big");
        let events = samples
            .calendar
            .into_iter()
            .map(|event| MockCalendarEvent {
                title: event.title,
                time: event.time,
            })
            .collect();
        let briefing = mock_briefing_text(samples.weather, events);
        assert!(briefing.contains("Seoul"));
        assert!(briefing.contains("22°C"));
        assert!(briefing.contains("Today's events: 3"));
        let items = vec![
            MockQuickItem {
                text: "Water".into(),
                done: true,
            },
            MockQuickItem {
                text: "Walk".into(),
                done: false,
            },
        ];
        assert_eq!(mock_quicklist_text(items), "☑ Water\n☐ Walk");
    }
    #[test]
    fn source_translation_vectors() {
        for (text, lang, expected) in [
            ("Hello", "en", "Hello"),
            ("Hello", "ja", "こんにちは"),
            ("Hello", "ko", "[Mock KO] Hello"),
            ("Hello", "zh", "你好"),
            ("How is the weather today", "ja", "今日の天気はどうですか"),
            ("Tell me today's schedule", "en", "Tell me today's schedule"),
            ("   ", "en", ""),
        ] {
            assert_eq!(mock_translate(text.into(), lang.into()), expected);
        }
        assert_eq!(
            mock_translate(format!("Hello{}", "?!".repeat(10000)), "en".into()),
            "Hello"
        );
        assert!(mock_translate("Unknown sentence".into(), "en".into()).starts_with("[Mock EN]"));
    }
}
