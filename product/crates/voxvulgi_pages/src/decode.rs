pub use sourcebook_kit::page_text::{decode, encoding_of, META_WINDOW};

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{EUC_KR, SHIFT_JIS, WINDOWS_1252};

    #[test]
    fn wp0373_a_page_is_decoded_by_its_charset() {
        let korean = "<title>\u{D55C}\u{AD6D}\u{C5B4} \u{C0AC}\u{C9C4}</title><img alt=\"\u{C5EC}\u{B984}\">";
        let japanese = "<title>\u{65E5}\u{672C}\u{8A9E}\u{306E}\u{5199}\u{771F}</title><img alt=\"\u{590F}\u{30B5}\u{30DE}\u{30FC}\">";
        let (euc_kr, shift_jis) = (EUC_KR.encode(korean).0.into_owned(), SHIFT_JIS.encode(japanese).0.into_owned());
        assert!(std::str::from_utf8(&euc_kr).is_err() && std::str::from_utf8(&shift_jis).is_err());
        // the Content-Type's charset, in any case and with quotes
        for kind in ["text/html; charset=euc-kr", "text/html;charset=\"EUC-KR\"", "Text/HTML; Charset = 'ks_c_5601-1987' ; x=1"] {
            assert_eq!(decode(kind, &euc_kr), korean, "{kind}");
        }
        assert_eq!(decode("text/html; charset=Shift_JIS", &shift_jis), japanese);
        // no charset in the Content-Type: a <meta> in the first 1,024 bytes (charset or http-equiv)
        let with_meta = |meta: &str, page: &[u8]| [meta.as_bytes(), page].concat();
        assert_eq!(decode("text/html", &with_meta("<meta charset=\"euc-kr\">", &euc_kr)), format!("<meta charset=\"euc-kr\">{korean}"));
        let equiv = "<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=shift_jis\">";
        assert_eq!(decode("", &with_meta(equiv, &shift_jis)), format!("{equiv}{japanese}"));
        // the Content-Type wins over the <meta>; a byte order mark wins over the <meta> and is left out
        assert_eq!(decode("text/html; charset=euc-kr", &with_meta("<meta charset=\"shift_jis\">", &euc_kr)), format!("<meta charset=\"shift_jis\">{korean}"));
        assert_eq!(decode("text/html", &with_meta("\u{FEFF}<meta charset=\"euc-kr\">", korean.as_bytes())), format!("<meta charset=\"euc-kr\">{korean}"));
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("<p>\u{D55C}</p>".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(decode("text/html", &utf16), "<p>\u{D55C}</p>");
        // a <meta> beyond the first 1,024 bytes is not looked for: UTF-8, the bytes that are no UTF-8 as U+FFFD
        let far = with_meta(&format!("<!--{}--><meta charset=\"euc-kr\">", "x".repeat(META_WINDOW)), &euc_kr);
        let read = decode("text/html", &far);
        assert!(read.contains('\u{FFFD}') && !read.contains('\u{D55C}') && read.contains("<meta charset=\"euc-kr\">"));
        // a label no encoding has reads as UTF-8; a wrong label is followed (the text is wrong, nothing fails)
        assert_eq!(decode("text/html; charset=x-no-such-thing", korean.as_bytes()), korean);
        assert_eq!(decode("text/html; charset=", korean.as_bytes()), korean);
        let wrong = decode("text/html; charset=shift_jis", &euc_kr);
        assert!(wrong != korean && wrong.contains("<title>") && wrong.contains("</title>"));
        // a page that says UTF-16 in an ASCII <meta> is UTF-8; plain UTF-8 and bad UTF-8 without any label
        assert_eq!(decode("text/html", &with_meta("<meta charset=\"utf-16\">", korean.as_bytes())), format!("<meta charset=\"utf-16\">{korean}"));
        assert_eq!((decode("", korean.as_bytes()), decode("text/html", &[b'a', 0xFF, b'b'])), (korean.to_owned(), "a\u{FFFD}b".to_owned()));
        assert_eq!(encoding_of("text/html; charset=latin1", b""), WINDOWS_1252);
    }
}
