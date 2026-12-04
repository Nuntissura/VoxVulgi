//! WP-0361 A08: every subscription URL of spike 2 (wp_runs/WP-0356/spike_02/search_raw.json, the 13
//! YouTube subscriptions for Summer or ODD YOUTH) gives the profile link the engine's identity rule
//! gives; the http and https rows of one channel are one source, shorts and videos two.

use std::collections::{BTreeMap, BTreeSet};
use voxvulgi_subjects::{profile_link, source_key};

const SPIKE2: [(&str, &str); 13] = [
    ("https://www.youtube.com/@summer_slice/videos", "youtube:@summer_slice/videos"),
    ("https://www.youtube.com/@summer_slice/shorts", "youtube:@summer_slice/shorts"),
    ("https://www.youtube.com/@ODD_YOUTH/videos", "youtube:@odd_youth/videos"),
    ("https://www.youtube.com/@ODD_YOUTH/shorts", "youtube:@odd_youth/shorts"),
    ("https://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos", "youtube:@\u{C740}\u{CC21}-summer/videos"),
    ("http://www.youtube.com/playlist?list=PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP", "youtube:playlist/PLfq6T_F4yVoagYifXC1lpr2Os5W-SCFWP"),
    ("http://www.youtube.com/playlist?list=PLFMdqb7vjRjkATwZN7VJGWghir679DEh1", "youtube:playlist/PLFMdqb7vjRjkATwZN7VJGWghir679DEh1"),
    ("http://www.youtube.com/playlist?list=PLEVK-TYefoJtpfp-FBhohi531NS7AQhLV", "youtube:playlist/PLEVK-TYefoJtpfp-FBhohi531NS7AQhLV"),
    ("http://www.youtube.com/playlist?list=PLC4rK9IJiNjTFgMbx9nJWVeb8OX46cXYQ", "youtube:playlist/PLC4rK9IJiNjTFgMbx9nJWVeb8OX46cXYQ"),
    ("http://www.youtube.com/@ODD_YOUTH/videos", "youtube:@odd_youth/videos"),
    ("http://www.youtube.com/@ODD_YOUTH/shorts", "youtube:@odd_youth/shorts"),
    ("http://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/videos", "youtube:@\u{C740}\u{CC21}-summer/videos"),
    ("http://www.youtube.com/@%EC%9D%80%EC%B0%A1-summer/shorts", "youtube:@\u{C740}\u{CC21}-summer/shorts"),
];

#[test]
fn wp0361_spike2_urls() {
    let mut by_link: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (url, want) in SPIKE2 {
        let link = profile_link("youtube", url, None);
        assert_eq!(link.link, want, "{url}");
        assert_eq!((link.service.as_str(), link.profile_id.as_deref()), ("youtube", None));
        let key = source_key(&link.link);
        assert_eq!(key.len(), 32);
        assert!(key.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        by_link.entry(link.link).or_default().push(url);
    }
    // 13 subscriptions, 10 sources, the three duplicate pairs spike 8 found (http and https rows)
    assert_eq!(by_link.len(), 10);
    let twice: BTreeSet<&str> = by_link.iter().filter(|(_, urls)| urls.len() == 2).map(|(link, _)| link.as_str()).collect();
    assert_eq!(twice, BTreeSet::from(["youtube:@odd_youth/shorts", "youtube:@odd_youth/videos", "youtube:@\u{C740}\u{CC21}-summer/videos"]));
    assert!(by_link.values().all(|urls| urls.len() <= 2));
    // shorts and videos of one channel are two sources; playlist ids keep their case
    assert_ne!(source_key("youtube:@odd_youth/shorts"), source_key("youtube:@odd_youth/videos"));
    assert!(by_link.contains_key("youtube:playlist/PLFMdqb7vjRjkATwZN7VJGWghir679DEh1"));
    assert_ne!(source_key("youtube:playlist/PLFMdqb7vjRjkATwZN7VJGWghir679DEh1"), source_key("youtube:playlist/plfmdqb7vjrjkatwzn7vjgwghir679deh1"));
    // the percent-encoded Hangul handle and the raw Hangul handle are one source
    assert_eq!(profile_link("youtube", "https://www.youtube.com/@\u{C740}\u{CC21}-summer/videos", None).link, SPIKE2[4].1);
    // si and utm_* are dropped
    assert_eq!(profile_link("youtube", "https://www.youtube.com/@ODD_YOUTH/shorts?si=Ab12&utm_source=share", None).link, "youtube:@odd_youth/shorts");
}
