use std::sync::LazyLock;

use laravel::http::Download;
use laravel::stream;
use regex::Regex;

use super::ExportRow;

/// How many rows go out in one piece.
const PIECE: usize = 500;

const HEADER: &str = "time,name,hostname,pathname,referrer_domain,channel,utm_source,utm_medium,utm_campaign,\
    country,region,city,browser,os,device,language,props,revenue,currency\n";

/// The rows as a download, written as it is sent. The columns are named here, so a visitor or
/// session id cannot slip in.
pub(super) fn download(name: String, rows: Vec<ExportRow>) -> Download {
    let mut rows = rows.into_iter();
    let mut header = Some(HEADER.to_owned());
    let pieces = std::iter::from_fn(move || {
        if header.is_none() && rows.len() == 0 {
            return None;
        }
        let mut piece = header.take().unwrap_or_default();
        for row in rows.by_ref().take(PIECE) {
            write_row(&mut piece, &row);
        }
        Some(piece)
    });
    Download::stream(name, stream::iter(pieces)).content_type("text/csv; charset=utf-8")
}

fn write_row(out: &mut String, r: &ExportRow) {
    let cells = [
        &r.time,
        &r.name,
        &r.hostname,
        &r.pathname,
        &r.referrer_domain,
        &r.channel,
        &r.utm_source,
        &r.utm_medium,
        &r.utm_campaign,
        &r.country,
        &r.region,
        &r.city,
        &r.browser,
        &r.os,
        &r.device,
        &r.language,
        &r.props,
        &r.revenue,
        &r.currency,
    ];
    for (i, cell) in cells.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_cell(out, cell);
    }
    out.push('\n');
}

fn write_cell(out: &mut String, value: &str) {
    // Spreadsheets would run visitor-controlled text that starts like this as a formula.
    let plain = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        "'"
    } else {
        ""
    };
    let quoted = value == r"\."
        || value.contains([',', '"', '\r', '\n'])
        || (plain.is_empty() && value.starts_with(char::is_whitespace));
    if !quoted {
        out.push_str(plain);
        out.push_str(value);
        return;
    }
    out.push('"');
    out.push_str(plain);
    out.push_str(&value.replace('"', "\"\""));
    out.push('"');
}

pub(super) fn slug(name: &str) -> String {
    static OTHER: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-z0-9]+").expect("constant slug pattern"));
    let lower = name.to_lowercase();
    match OTHER.replace_all(&lower, "-").trim_matches('-') {
        "" => "site".into(),
        slug => slug.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_plain_text() {
        for (value, want) in [
            ("", ""),
            ("/a", "/a"),
            ("=1+1", "'=1+1"),
            ("+1", "'+1"),
            ("-1", "'-1"),
            ("@x", "'@x"),
            ("\tx", "'\tx"),
            ("\rx", "\"'\rx\""),
            ("=a,\"b\"", "\"'=a,\"\"b\"\"\""),
            ("a\nb", "\"a\nb\""),
            (" x", "\" x\""),
            (r"\.", "\"\\.\""),
        ] {
            let mut out = String::new();
            write_cell(&mut out, value);
            assert_eq!(out, want, "{value:?}");
        }
    }

    #[test]
    fn names_become_file_names() {
        assert_eq!(slug("Harbor  Coffee!"), "harbor-coffee");
        assert_eq!(slug("\"; evil=\r\n"), "evil");
        assert_eq!(slug("日本"), "site");
    }
}
