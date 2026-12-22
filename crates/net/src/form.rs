//! E143-M3: a form's entry list as a request (HTML §4.10.21.3).

use url::Url;

/// The URL to load for `entries` submitted to `action` and, for a POST, its
/// body as (content type, bytes) in the encoding `enctype` names. A GET puts
/// the entries in place of the query. A value `None` is the empty file of a file
/// input.
pub fn submission(
    mut action: Url,
    post: bool,
    enctype: &str,
    entries: &[(String, Option<String>)],
) -> (Url, Option<(String, Vec<u8>)>) {
    let crlf = |s: &str| {
        s.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
    };
    let files = entries.iter().map(|(_, v)| v.is_none());
    let entries = entries.iter().map(|(n, v)| (crlf(n), crlf(v.as_deref().unwrap_or(""))));
    if post && enctype == "text/plain" {
        let body: String = entries.map(|(n, v)| format!("{n}={v}\r\n")).collect();
        return (action, Some((enctype.to_string(), body.into_bytes())));
    }
    if post && enctype == "multipart/form-data" {
        // E143-M11: one that no entry can know.
        let mut random = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
            .expect("the system gives random bytes");
        let random: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let boundary = format!("----StarfishFormBoundary{random}");
        let mut body = String::new();
        for ((n, v), file) in entries.zip(files) {
            let n = n.replace('\n', "%0A").replace('\r', "%0D").replace('"', "%22");
            let head = format!("Content-Disposition: form-data; name=\"{n}\"");
            let file = match file {
                true => "; filename=\"\"\r\nContent-Type: application/octet-stream",
                false => "",
            };
            body.push_str(&format!("--{boundary}\r\n{head}{file}\r\n\r\n{v}\r\n"));
        }
        body.push_str(&format!("--{boundary}--\r\n"));
        let content_type = format!("{enctype}; boundary={boundary}");
        return (action, Some((content_type, body.into_bytes())));
    }
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    let query = out.extend_pairs(entries).finish();
    if post {
        return (action, Some((enctype.to_string(), query.into_bytes())));
    }
    action.set_query(Some(query.as_str()).filter(|q| !q.is_empty()));
    (action, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_encoding() {
        let url = Url::parse("http://h/a?b=c").unwrap();
        let entries = [("n\"m".to_string(), Some("x\ny &".to_string()))];
        let body = |enctype| {
            let (to, post) = submission(url.clone(), true, enctype, &entries);
            assert_eq!(to, url);
            let (content_type, body) = post.unwrap();
            (content_type, String::from_utf8(body).unwrap())
        };
        let (_, text) = body("application/x-www-form-urlencoded");
        assert_eq!(text, "n%22m=x%0D%0Ay+%26");
        assert_eq!(body("text/plain").1, "n\"m=x\r\ny &\r\n");
        let (content_type, text) = body("multipart/form-data");
        let mark = content_type.split_once("boundary=").unwrap().1;
        assert_ne!(content_type, body("multipart/form-data").0, "no entry can guess it");
        let head = "Content-Disposition: form-data; name=\"n%22m\"";
        assert_eq!(text, format!("--{mark}\r\n{head}\r\n\r\nx\r\ny &\r\n--{mark}--\r\n"));
        let get = submission(url.clone(), false, "", &entries);
        assert_eq!(get.0.as_str(), "http://h/a?n%22m=x%0D%0Ay+%26");
        assert!(get.1.is_none());
        let (_, file) = submission(url, true, "multipart/form-data", &[("f".into(), None)]);
        let file = String::from_utf8(file.unwrap().1).unwrap();
        let head = "name=\"f\"; filename=\"\"\r\nContent-Type: application/octet-stream";
        assert!(file.contains(&format!("{head}\r\n\r\n\r\n--")), "{file}");
    }
}
