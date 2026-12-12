//! Challenge markers (F7, interface.gates.challenge_markers, VV-0367-TD-030), read in the first 64 KiB of an answer,
//! compared lowercased.

pub const WINDOW: usize = 65_536;
pub const STRONG: [&str; 8] = [
    "cf-chl", "challenge-platform", "cf_chl_opt", "/cdn-cgi/challenge-platform/", "px-captcha", "captcha-delivery",
    "please verify you are a human", "are you a robot",
];
pub const TITLE_ONLY: [&str; 3] = ["just a moment...", "attention required!", "access denied"];
pub const WIDGET: [&str; 3] = ["g-recaptcha", "h-captcha", "hcaptcha.com/1/api.js"];

/// What the first 64 KiB hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Markers {
    /// A strong marker anywhere.
    pub strong: bool,
    /// A title-only or widget marker inside `<title>`.
    pub title: bool,
    /// A widget marker anywhere.
    pub widget: bool,
}

impl Markers {
    pub fn any(self) -> bool {
        self.strong || self.title || self.widget
    }
}

pub fn scan(body: &[u8]) -> Markers {
    let head = String::from_utf8_lossy(&body[..body.len().min(WINDOW)]).to_ascii_lowercase();
    let title = head.find("<title").and_then(|at| {
        let open = at + head[at..].find('>')? + 1;
        let close = head[open..].find("</title").map_or(head.len(), |end| open + end);
        Some(&head[open..close])
    });
    Markers {
        strong: STRONG.iter().any(|m| head.contains(m)),
        title: title.is_some_and(|t| TITLE_ONLY.iter().chain(WIDGET.iter()).any(|m| t.contains(m))),
        widget: WIDGET.iter().any(|m| head.contains(m)),
    }
}

/// An HTML answer by its Content-Type.
pub fn is_html(content_type: &str) -> bool {
    let lower = content_type.to_ascii_lowercase();
    lower.contains("text/html") || lower.contains("application/xhtml")
}
