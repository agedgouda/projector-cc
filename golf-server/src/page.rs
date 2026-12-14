//! The game page with preview-card tags, so a shared challenge link shows
//! "Can you beat 3 strokes?" in chats and social apps.

use crate::token::Round;

pub struct Card {
    pub title: String,
    pub description: String,
    /// Absolute URL of the page itself.
    pub url: String,
}

const DESCRIPTION: &str = "Minigolf at Project Console Country Club. Play the course, then send the link to a friend to see who wins. No sign-up, nothing stored.";

pub fn home_card(public_url: &str) -> Card {
    Card {
        title: "Minigolf: play a round, send a challenge".to_owned(),
        description: DESCRIPTION.to_owned(),
        url: format!("{public_url}/"),
    }
}

pub fn challenge_card(public_url: &str, token: &str, round: &Round) -> Card {
    let who = round.nickname.as_deref().unwrap_or("A friend");
    let n = round.strokes();
    let one_hole = round.outcomes.len() == 1;
    let title = if !round.holed() {
        format!("{who} scored {n}. Can you beat that?")
    } else if one_hole && n == 1 {
        format!("{who} got a hole in one. Can you match it?")
    } else if one_hole {
        format!("{who} holed it in {n} strokes. Can you beat that?")
    } else {
        format!("{who} went round in {n} strokes. Can you beat that?")
    };
    Card {
        title,
        description: DESCRIPTION.to_owned(),
        url: format!("{public_url}/c/{token}"),
    }
}

pub fn live_card(public_url: &str, id: &str, host: &str) -> Card {
    Card {
        title: format!("{host} invited you to a live round of minigolf"),
        description: DESCRIPTION.to_owned(),
        url: format!("{public_url}/g/{id}"),
    }
}

/// The path part of the public URL, with a trailing slash: "/golf/" for
/// `https://example.com/golf`, "/" for `http://localhost:8080`.
pub fn base_path(public_url: &str) -> String {
    let after_scheme = public_url.split_once("://").map_or(public_url, |(_, r)| r);
    let path = after_scheme.find('/').map_or("", |i| &after_scheme[i..]);
    format!("{}/", path.trim_end_matches('/'))
}

/// `index.html` with a `<base>` so its files load from the right place on
/// any page (including `/c/TOKEN`, and when the site lives under a path),
/// plus the card's tags (and the challenge token, for the game).
/// What the page tells the game beyond the card, in a `<meta>` tag.
pub enum Extra<'a> {
    None,
    /// A challenge link: the token, and the course it was played on.
    Challenge {
        token: &'a str,
        course_version: u8,
    },
    /// A live game's invite link: its id, course, and who made it.
    Live {
        id: &'a str,
        course_version: u8,
        host: &'a str,
    },
    /// A line for the start screen, such as why a link didn't work.
    Note(&'a str),
}

pub fn render(index_html: &str, public_url: &str, card: &Card, extra: Extra) -> String {
    let title = escape(&card.title);
    let description = escape(&card.description);
    let url = escape(&card.url);
    let image = escape(&format!("{public_url}/og.png"));
    let mut tags = format!(
        r#"<meta name="description" content="{description}">
<meta property="og:type" content="website">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{description}">
<meta property="og:url" content="{url}">
<meta property="og:image" content="{image}">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="{title}">
<meta name="twitter:description" content="{description}">
<meta name="twitter:image" content="{image}">
"#
    );
    match extra {
        Extra::None => {}
        Extra::Challenge {
            token,
            course_version,
        } => tags.push_str(&format!(
            "<meta name=\"golf-challenge\" content=\"{}\" data-course=\"{course_version}\">\n",
            escape(token),
        )),
        Extra::Live {
            id,
            course_version,
            host,
        } => tags.push_str(&format!(
            "<meta name=\"golf-live\" content=\"{}\" data-course=\"{course_version}\" data-host=\"{}\">\n",
            escape(id),
            escape(host),
        )),
        Extra::Note(text) => tags.push_str(&format!(
            "<meta name=\"golf-note\" content=\"{}\">\n",
            escape(text)
        )),
    }
    let with_title = index_html.replacen(
        "<title>Minigolf</title>",
        &format!("<title>{title}</title>"),
        1,
    );
    let base = format!("<head>\n<base href=\"{}\">", escape(&base_path(public_url)));
    with_title
        .replacen("<head>", &base, 1)
        .replacen("</head>", &format!("{tags}</head>"), 1)
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use golf_core::Shot;

    const INDEX: &str = "<html><head><title>Minigolf</title></head><body></body></html>";

    #[test]
    fn challenge_card_names_the_score() {
        let two = vec![Shot::new(3072, 120), Shot::new(2203, 202)];
        let mill = vec![Shot::timed(3100, 160, 120)];
        let round = Round::play(2, vec![two.clone(), mill], Some("Sam")).unwrap();
        let card = challenge_card("https://golf.example", "TOKEN", &round);
        assert_eq!(
            card.title,
            "Sam went round in 3 strokes. Can you beat that?"
        );
        assert_eq!(card.url, "https://golf.example/c/TOKEN");

        // Old one-hole links read as they always did.
        let old = Round::play(1, vec![two], Some("Sam")).unwrap();
        let card = challenge_card("https://golf.example", "T", &old);
        assert_eq!(card.title, "Sam holed it in 2 strokes. Can you beat that?");
        let ace = Round::play(1, vec![vec![Shot::new(3219, 230)]], None).unwrap();
        let card = challenge_card("https://golf.example", "T", &ace);
        assert_eq!(card.title, "A friend got a hole in one. Can you match it?");
    }

    #[test]
    fn render_adds_tags_and_token() {
        let card = home_card("https://golf.example");
        let challenge = Extra::Challenge {
            token: "abc_-1",
            course_version: 2,
        };
        let html = render(INDEX, "https://golf.example", &card, challenge);
        assert!(
            html.contains(r#"<meta property="og:image" content="https://golf.example/og.png">"#)
        );
        assert!(html.contains(r#"<meta name="golf-challenge" content="abc_-1" data-course="2">"#));
        assert!(html.contains("<title>Minigolf: play a round, send a challenge</title>"));
        assert!(html.find("og:title").unwrap() < html.find("</head>").unwrap());
    }

    #[test]
    fn live_invite_has_its_tag() {
        let card = live_card("https://golf.example", "ID", "Sam");
        assert_eq!(card.title, "Sam invited you to a live round of minigolf");
        let extra = Extra::Live {
            id: "ID",
            course_version: 4,
            host: "Sam",
        };
        let html = render(INDEX, "https://golf.example", &card, extra);
        assert!(
            html.contains(
                r#"<meta name="golf-live" content="ID" data-course="4" data-host="Sam">"#
            )
        );
    }

    #[test]
    fn base_follows_the_public_path() {
        assert_eq!(base_path("https://project-console.com/golf"), "/golf/");
        assert_eq!(base_path("https://project-console.com/golf/"), "/golf/");
        assert_eq!(base_path("http://localhost:8080"), "/");
        let html = render(
            INDEX,
            "https://x.example/golf",
            &home_card("p"),
            Extra::None,
        );
        assert!(html.starts_with("<html><head>\n<base href=\"/golf/\">"));
    }

    #[test]
    fn text_is_escaped() {
        let card = Card {
            title: "a\"><script>".into(),
            description: "&".into(),
            url: "u".into(),
        };
        let html = render(INDEX, "p", &card, Extra::None);
        assert!(!html.contains("<script>"));
        assert!(html.contains("a&quot;&gt;&lt;script&gt;"));
    }
}
