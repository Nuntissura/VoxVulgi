use serde_json::json;
use voxvulgi_gates::fetcher::search::{PictureApi, PictureProvider};

#[test]
fn wp0373_fixed_hosts_and_missing_source_page() {
    let naver = PictureApi::Naver("client-test".into(), "test-secret".into());
    let url = naver.endpoint(&json!({"query":"써머 & 사진","page":2,"fixture_url":"https://example.test/"})).unwrap();
    assert_eq!(url.host_str(), Some("openapi.naver.com"));
    assert!(url.query_pairs().any(|(key,value)| key=="start" && value=="21"));
    assert!(!url.as_str().contains("test-secret"));
    let row = naver.results(br#"{"items":[{"link":"https://img.example/p.jpg","sizewidth":"1440","sizeheight":"1080"}]}"#).unwrap();
    assert!(row[0]["page_link"].is_null());
    assert_eq!(row[0]["width"], 1440);
    assert!(naver.results(br#"{"items":[{"link":"https://img.example/p.jpg","title":"test-secret"}]}"#).is_err());
    let brave = PictureApi::Brave("test-token".into());
    assert!(brave.endpoint(&json!({"query":"example","page":2})).is_err());
    let url = brave.endpoint(&json!({"query":"example", "locale":"ko","market":"KR"})).unwrap();
    assert_eq!(url.host_str(),Some("api.search.brave.com"));
    assert!(!url.as_str().contains("test-token"));
    assert!(url.query_pairs().any(|(k,v)| k=="search_lang" && v=="ko"));
    assert!(brave.results(br#"{"results":[{"properties":{"url":"javascript:alert()"}}]}"#).is_err());
}
