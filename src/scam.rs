//! Scam and fraud detector: runs on each computer over the messages it shows.
//!
//! Nothing is sent anywhere. It flags the usual tricks seen in messengers:
//! asking for an SMS / login code, a seed phrase or card details; links to
//! look-alike sites (stearncommunity, discorcl, sberbank-bonus.xyz, a Cyrillic
//! "а" inside a Latin name, punycode); "send 1 BTC, get 2 back"; fake support
//! or bank security that threatens a blocked account; prizes, "free Nitro";
//! guaranteed profit; programs sent as files (.exe, .scr, "photo.jpg.exe").
//!
//! Each sign has a weight; a message from someone you never added counts a
//! little more. Weak single signs (one "urgent", one "prize") are not shown:
//! the point is to warn when it matters, not to nag about every message.

/// How sure the detector is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Caution,
    Danger,
}

/// One reason, as an i18n key (`scam_*`).
pub type Reason = &'static str;

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub level: Level,
    pub reasons: Vec<Reason>,
    /// Links that look like someone else's site: (host, the real site it imitates).
    pub fakes: Vec<(String, String)>,
}

/// What is wrong with a link (empty `reasons` = nothing found).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LinkInfo {
    pub host: String,
    pub imitates: Option<String>,
    pub reasons: Vec<Reason>,
    pub danger: bool,
}

/// Well-known sites people get phished for: a name and its real domains.
const BRANDS: &[(&str, &[&str])] = &[
    ("steam", &["steampowered.com", "steamcommunity.com", "steamstatic.com", "steam.tv"]),
    ("steamcommunity", &["steamcommunity.com"]),
    ("steampowered", &["steampowered.com"]),
    ("discord", &["discord.com", "discord.gg", "discordapp.com", "discord.media", "discordapp.net", "discord.new"]),
    ("telegram", &["telegram.org", "t.me", "telegram.me"]),
    ("whatsapp", &["whatsapp.com", "wa.me"]),
    ("paypal", &["paypal.com", "paypal.me"]),
    ("google", &["google.com", "google.ru", "goo.gl", "youtube.com", "gmail.com"]),
    ("youtube", &["youtube.com", "youtu.be"]),
    ("apple", &["apple.com", "icloud.com"]),
    ("icloud", &["icloud.com"]),
    ("microsoft", &["microsoft.com", "live.com", "outlook.com", "office.com"]),
    ("github", &["github.com", "github.io", "githubusercontent.com"]),
    ("binance", &["binance.com"]),
    ("metamask", &["metamask.io"]),
    ("coinbase", &["coinbase.com"]),
    ("trustwallet", &["trustwallet.com"]),
    ("sberbank", &["sberbank.ru", "sber.ru", "sberbank.com"]),
    ("tinkoff", &["tinkoff.ru", "tbank.ru"]),
    ("gosuslugi", &["gosuslugi.ru"]),
    ("vtb", &["vtb.ru"]),
    ("alfabank", &["alfabank.ru"]),
    ("yandex", &["yandex.ru", "ya.ru", "yandex.com"]),
    ("ozon", &["ozon.ru"]),
    ("wildberries", &["wildberries.ru", "wb.ru"]),
    ("avito", &["avito.ru"]),
    ("vkontakte", &["vk.com"]),
    ("epicgames", &["epicgames.com"]),
    ("roblox", &["roblox.com"]),
    ("instagram", &["instagram.com"]),
    ("facebook", &["facebook.com", "fb.com"]),
    ("netflix", &["netflix.com"]),
    ("amazon", &["amazon.com", "amazon.de"]),
    ("privatbank", &["privatbank.ua"]),
    ("monobank", &["monobank.ua"]),
];

const SHORTENERS: &[&str] = &["bit.ly", "tinyurl.com", "clck.ru", "cutt.ly", "goo.su", "t.co", "is.gd", "rb.gy", "shorturl.at", "tiny.cc", "ow.ly", "v.gd", "u.to", "qps.ru", "lnkd.in", "s.id"];

/// Top-level domains that are mostly used for throwaway sites.
const CHEAP_TLDS: &[&str] = &["zip", "mov", "top", "xyz", "click", "icu", "gq", "tk", "ml", "cf", "ga", "buzz", "rest", "cam", "cyou", "sbs", "lol", "monster"];

const RISKY_EXT: &[&str] = &["exe", "scr", "bat", "cmd", "com", "msi", "vbs", "vbe", "js", "jse", "wsf", "ps1", "lnk", "hta", "cpl", "jar", "apk", "reg", "pif", "appx", "msix", "iso", "img"];

fn any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

/// Levenshtein distance (small strings only).
fn dist(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Letters people swap in fake names: rn→m, 1→l, 0→o, cl→d, vv→w.
fn unconfuse(s: &str) -> String {
    s.replace("rn", "m").replace("vv", "w").replace("cl", "d").replace('1', "l").replace('0', "o").replace('3', "e").replace('5', "s")
}

fn is_ascii_letter_domain(host: &str) -> bool {
    host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

/// Mixed alphabets in one name (a Cyrillic "а" inside "pаypal").
fn mixed_script(host: &str) -> bool {
    let latin = host.chars().any(|c| c.is_ascii_alphabetic());
    let other = host.chars().any(|c| c.is_alphabetic() && !c.is_ascii());
    latin && other
}

fn official(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// The links in a text: http(s)://…, www.…, or bare "name.tld/…".
pub fn links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '«' | '»' | '(' | ')' | '[' | ']')) {
        let t = raw.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '`' | '*'));
        if t.len() < 4 {
            continue;
        }
        let lower = t.to_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
            out.push(t.to_string());
            continue;
        }
        if t.contains('@') && !t.contains('/') {
            continue; // an e-mail address
        }
        let host = lower.split(['/', '?', '#']).next().unwrap_or("");
        let host = host.split(':').next().unwrap_or("");
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() < 2 || labels.iter().any(|l| l.is_empty()) {
            continue;
        }
        let tld = labels[labels.len() - 1];
        let tld_ok = (2..=24).contains(&tld.chars().count()) && tld.chars().all(|c| c.is_alphabetic()) || tld.starts_with("xn--");
        let first_ok = labels[0].chars().count() >= 2 && labels[0].chars().any(|c| c.is_alphanumeric());
        if tld_ok && first_ok && host.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-') {
            out.push(t.to_string());
        }
    }
    out
}

/// The host of a link, lowercased, without "www.".
pub fn host_of(url: &str) -> String {
    let lower = url.to_lowercase();
    let rest = lower.split("://").nth(1).unwrap_or(&lower);
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    // user:pass@host — everything before the last "@" is not the site
    let host = auth.rsplit('@').next().unwrap_or(auth);
    let host = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or(host) };
    host.trim_start_matches("www.").trim_end_matches('.').to_string()
}

/// Is this link likely a trap? Looks at the real host, not the text around it.
pub fn check_link(url: &str) -> LinkInfo {
    let host = host_of(url);
    let mut info = LinkInfo { host: host.clone(), ..Default::default() };
    if host.is_empty() {
        return info;
    }
    let lower = url.to_lowercase();
    let auth = lower.split("://").nth(1).unwrap_or(&lower).split(['/', '?', '#']).next().unwrap_or("");
    if auth.contains('@') {
        // "https://steamcommunity.com@evil.ru/" goes to evil.ru
        info.reasons.push("scam_at_trick");
        info.danger = true;
    }
    if host.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) || host.starts_with('[') {
        info.reasons.push("scam_ip_link");
    }
    if host.contains("xn--") {
        info.reasons.push("scam_punycode");
        info.danger = true;
    }
    if mixed_script(&host) {
        info.reasons.push("scam_mixed");
        info.danger = true;
    }
    if SHORTENERS.iter().any(|s| host == *s) {
        info.reasons.push("scam_short");
    }
    let labels: Vec<&str> = host.split('.').collect();
    let tld = labels.last().copied().unwrap_or("");
    if CHEAP_TLDS.contains(&tld) {
        info.reasons.push("scam_cheap_tld");
    }
    // look-alike of a known site
    let all_official = |h: &str| BRANDS.iter().any(|(_, d)| official(h, d));
    if !all_official(&host) && is_ascii_letter_domain(&host) {
        let body = &labels[..labels.len().saturating_sub(1)];
        'outer: for (brand, domains) in BRANDS {
            for part in body.iter().flat_map(|l| std::iter::once(*l).chain(l.split('-'))) {
                if part.len() < 4 {
                    continue;
                }
                let near = |p: &str| {
                    let d = dist(p, brand);
                    (p == *brand) || (brand.len() >= 5 && d >= 1 && d <= if brand.len() >= 9 { 2 } else { 1 })
                };
                let un = unconfuse(part);
                // contains the brand ("sberbank-bonus", "steamcommunity-gift") or nearly is it
                let contains = brand.len() >= 5 && part.contains(brand) && part != *brand;
                if near(part) || near(&un) || contains || (un != part && un.contains(brand) && brand.len() >= 5) {
                    info.imitates = Some(domains[0].to_string());
                    info.reasons.push("scam_lookalike");
                    info.danger = true;
                    break 'outer;
                }
            }
        }
    }
    if !is_ascii_letter_domain(&host) && !mixed_script(&host) {
        // all non-Latin (e.g. .рф): fine by itself
    }
    info
}

/// A file name that runs as a program when opened (or hides as a picture).
pub fn risky_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    lower.contains('.') && RISKY_EXT.contains(&ext)
}

/// A crypto wallet address (Bitcoin, Ethereum-like, Tron).
fn has_wallet(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        (w.len() == 42 && w.starts_with("0x") && w[2..].chars().all(|c| c.is_ascii_hexdigit()))
            || ((26..=62).contains(&w.len()) && (w.starts_with("bc1") || w.starts_with('1') || w.starts_with('3')) && w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(|c| c.is_ascii_alphabetic()) && w.len() >= 26 && !w.chars().all(|c| c.is_ascii_digit()))
            || (w.len() == 34 && w.starts_with('T'))
    })
}

/// A card number: 13–19 digits (spaces or dashes allowed) passing the Luhn check.
pub fn has_card_number(text: &str) -> bool {
    let mut digits: Vec<u32> = Vec::new();
    let flush = |d: &mut Vec<u32>| -> bool {
        let ok = (13..=19).contains(&d.len()) && luhn(d);
        d.clear();
        ok
    };
    for ch in text.chars() {
        if let Some(v) = ch.to_digit(10) {
            digits.push(v);
        } else if ch == ' ' || ch == '-' {
            continue;
        } else if flush(&mut digits) {
            return true;
        }
    }
    flush(&mut digits)
}

fn luhn(d: &[u32]) -> bool {
    let mut sum = 0;
    for (i, v) in d.iter().rev().enumerate() {
        let mut x = *v;
        if i % 2 == 1 {
            x *= 2;
            if x > 9 {
                x -= 9;
            }
        }
        sum += x;
    }
    sum % 10 == 0
}

/// Twelve or twenty-four plain lowercase words in a row: a wallet seed phrase.
pub fn looks_like_seed(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    if !(words.len() == 12 || words.len() == 15 || words.len() == 18 || words.len() == 24) {
        return false;
    }
    words.iter().all(|w| (3..=8).contains(&w.len()) && w.chars().all(|c| c.is_ascii_lowercase()))
}

/// Something secret I'm about to send: a code, a seed phrase, card details.
/// Returns the i18n key of the warning.
pub fn outgoing_secret(text: &str) -> Option<Reason> {
    let t = text.trim();
    let lower = t.to_lowercase();
    if looks_like_seed(&lower) {
        return Some("scam_out_seed");
    }
    if has_card_number(t) || any(&lower, &["cvv", "cvc", "срок действия карты"]) {
        return Some("scam_out_card");
    }
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    let year = digits == 4 && (t.starts_with("19") || t.starts_with("20"));
    let only_code = (4..=8).contains(&digits) && !year && t.chars().all(|c| c.is_ascii_digit() || c == ' ' || c == '-');
    let said_code = (4..=8).contains(&digits) && any(&lower, &["код", "code", "смс", "sms", "пароль", "password"]);
    if only_code || said_code {
        return Some("scam_out_code");
    }
    None
}

/// Check a message. `stranger`: from someone I never added.
pub fn check(text: &str, stranger: bool) -> Option<Verdict> {
    let lower = text.to_lowercase();
    let mut score = 0.0f32;
    let mut reasons: Vec<Reason> = Vec::new();
    let mut add = |r: Reason, w: f32, s: &mut f32| {
        if !reasons.contains(&r) {
            reasons.push(r);
            *s += w;
        }
    };

    // codes, passwords, seed phrases, card data
    let wants = any(&lower, &["скажи", "скажите", "пришли", "пришлите", "отправь", "отправьте", "назови", "назовите", "продиктуй", "продиктуйте", "сообщи", "сообщите", "скинь", "скиньте", "введи", "введите", "send me", "tell me", "give me", "share", "what is the", "type the", "dictate", "надішли", "скажіть", "назвіть", "повідомте"]);
    let code = any(&lower, &["код из смс", "код из sms", "код из сообщения", "код подтверждения", "код с смс", "смс-код", "смс код", "sms code", "sms-код", "verification code", "login code", "one-time code", "2fa code", "auth code", "одноразовый код", "код из приложения", "код, который пришёл", "код который пришел", "код, который пришел", "код що прийшов", "код з смс"]);
    if code && (wants || stranger) {
        add("scam_code", 3.0, &mut score);
    }
    if any(&lower, &["seed phrase", "seed-phrase", "сид фраз", "сид-фраз", "сидфраз", "мнемоническ", "recovery phrase", "secret phrase", "private key", "приватный ключ", "секретную фразу", "12 слов", "24 слова"]) && (wants || stranger) {
        add("scam_seed", 3.0, &mut score);
    }
    if any(&lower, &["cvv", "cvc", "номер карты", "номер вашей карты", "card number", "срок действия карты", "пин-код карты", "pin code", "три цифры на обороте", "3 цифры на обороте", "номер картки"]) && (wants || stranger) {
        add("scam_card", 3.0, &mut score);
    }

    // links
    let mut fakes = Vec::new();
    for l in links(text) {
        let info = check_link(&l);
        for r in &info.reasons {
            let w = match *r {
                "scam_lookalike" | "scam_at_trick" | "scam_mixed" => 3.0,
                "scam_punycode" => 2.0,
                "scam_cheap_tld" => 0.8,
                _ => 0.6,
            };
            add(r, w, &mut score);
        }
        if let Some(real) = info.imitates {
            fakes.push((info.host, real));
        }
    }

    // crypto: doubling, giveaways, wallets
    let crypto = any(&lower, &["btc", "bitcoin", "биткоин", "eth", "ethereum", "usdt", "крипт", "crypto", "tether", "ton ", "toncoin", "wallet", "кошел"]);
    let doubling = any(&lower, &["удво", "удваив", "x2", "х2", "double your", "doubled", "get 2", "получите 2", "получишь 2", "вернём вдвое", "send 1", "отправь 1", "отправьте 1", "back double", "подвоїмо"]);
    if crypto && doubling {
        add("scam_crypto", 3.0, &mut score);
    } else if crypto && any(&lower, &["airdrop", "аирдроп", "giveaway", "раздач", "розіграш", "бесплатн", "free "]) {
        add("scam_crypto", 2.0, &mut score);
    }
    if has_wallet(text) && (doubling || any(&lower, &["переведи", "переведите", "send", "отправь", "отправьте", "оплат", "pay "])) {
        add("scam_wallet", 1.5, &mut score);
    }

    // fake support / account threats
    if any(&lower, &["служба безопасности", "службы безопасности банка", "security service", "support team", "служба поддержки discord", "discord support", "steam support", "техподдержка steam", "модератор steam", "trust and safety", "trust & safety", "администрация cybercord", "служба поддержки cybercord", "cybercord support"]) {
        add("scam_support", 1.5, &mut score);
    }
    if any(&lower, &["аккаунт будет заблокирован", "аккаунт заблокируют", "ваш аккаунт заблокирован", "account will be suspended", "account will be banned", "account will be disabled", "account has been compromised", "подтвердите аккаунт", "verify your account", "верифицируйте", "сомнительная операция", "подозрительная операция", "suspicious activity", "attempt to transfer", "попытка перевода", "оформлен кредит", "оформить кредит на вас", "безопасный счёт", "безопасный счет", "safe account"]) {
        add("scam_threat", 2.0, &mut score);
    }
    // prizes, free stuff
    if any(&lower, &["вы выиграли", "ты выиграл", "you won", "you have won", "you've won", "приз", "prize", "free nitro", "бесплатный nitro", "бесплатные скины", "free skins", "claim your", "заберите", "забери подарок", "получи подарок", "подарок для вас", "ви виграли", "gift for you", "nitro for free"]) {
        add("scam_prize", 1.0, &mut score);
    }
    // investment schemes
    if any(&lower, &["гарантированный доход", "гарантированная прибыль", "guaranteed profit", "guaranteed return", "% в день", "% per day", "% daily", "пассивный доход от", "без риска", "risk-free", "risk free", "заработок от", "инвестируй", "x10 за", "гарантований дохід"]) {
        add("scam_invest", 2.0, &mut score);
    }
    // pressure
    if any(&lower, &["срочно", "немедленно", "urgent", "immediately", "within 24 hours", "в течение часа", "в течение 24", "только сегодня", "only today", "act now", "прямо сейчас", "терміново"]) {
        add("scam_urgent", 0.8, &mut score);
    }
    // a program sent as a "document" / "photo"
    for w in text.split_whitespace() {
        let lw = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '.').to_lowercase();
        let runs = [".exe", ".scr", ".bat", ".msi", ".apk", ".lnk", ".vbs", ".ps1", ".cmd", ".hta"];
        if !lw.contains("://") && runs.iter().any(|e| lw.len() > e.len() + 1 && lw.ends_with(e)) {
            add("scam_exe", 1.5, &mut score);
        }
    }

    if stranger && score > 0.0 {
        score += 0.7;
    }
    let level = if score >= 3.0 {
        Level::Danger
    } else if score >= 2.0 {
        Level::Caution
    } else {
        return None;
    };
    // the strongest reasons first
    let order = |r: &Reason| match *r {
        "scam_code" | "scam_seed" | "scam_card" | "scam_lookalike" | "scam_at_trick" | "scam_mixed" | "scam_crypto" => 0,
        "scam_threat" | "scam_punycode" | "scam_invest" | "scam_wallet" | "scam_exe" => 1,
        _ => 2,
    };
    reasons.sort_by_key(order);
    Some(Verdict { level, reasons, fakes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lvl(t: &str) -> Option<Level> {
        check(t, false).map(|v| v.level)
    }

    #[test]
    fn ordinary_talk_is_not_flagged() {
        for t in [
            "привет, вечером играем?",
            "Срочно нужен совет по пайке",
            "Скинь ссылку на github.com/sociocyber1/CyberCord",
            "смотри https://steamcommunity.com/id/friend — мой профиль",
            "код из ветки main не собирается",
            "вы выиграли спор, признаю :)",
            "у меня 1234 рубля",
            "https://discord.com/invite/abc",
            "my wallet is empty lol",
            "т.е. это работает, e.g. так",
            "версия 0.26.1 вышла",
        ] {
            assert_eq!(lvl(t), None, "{t}");
        }
    }

    #[test]
    fn classic_scams_are_flagged() {
        let cases = [
            ("Здравствуйте, это служба безопасности банка. Попытка перевода с вашей карты. Продиктуйте код из смс, чтобы отменить", Level::Danger),
            ("Hi! I accidentally reported you, tell me the code that was sent to your email, verification code, or account will be banned", Level::Danger),
            ("Free nitro for you! https://discorcl-gift.com/claim", Level::Danger),
            ("Забери скины: https://stearncommunity.ru/tradeoffer/new", Level::Danger),
            ("check https://steamcommunity.com@evil.example/login", Level::Danger),
            ("Elon giveaway! Send 1 BTC and get 2 BTC back: bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh", Level::Danger),
            ("Пришли сид-фразу от кошелька, я проверю", Level::Danger),
            ("Гарантированный доход 5% в день, инвестируй прямо сейчас", Level::Caution),
            ("https://sberbank-bonus.xyz/get", Level::Danger),
            ("https://xn--pypal-4ve.com/login", Level::Danger),
        ];
        for (t, want) in cases {
            let got = lvl(t);
            assert!(got.is_some() && got.unwrap() >= want, "{t}: {got:?}");
        }
    }

    #[test]
    fn links_and_hosts() {
        assert_eq!(links("see www.example.com, and https://a.b/c?d=1."), vec!["www.example.com", "https://a.b/c?d=1"]);
        assert!(links("e.g. т.е. 3.14 mail me at a@b.com").is_empty());
        assert_eq!(host_of("https://user@Evil.RU:8080/x"), "evil.ru");
        assert!(check_link("https://store.steampowered.com/app/1").reasons.is_empty());
        assert!(check_link("https://discord.gg/abc").reasons.is_empty());
        assert_eq!(check_link("https://dlscord.com/nitro").imitates.as_deref(), Some("discord.com"));
        assert!(check_link("https://раураl.com").danger || check_link("https://pаypal.com").danger);
        assert!(check_link("https://bit.ly/x").reasons.contains(&"scam_short"));
    }

    #[test]
    fn secrets_i_am_about_to_send() {
        assert_eq!(outgoing_secret("483 920"), Some("scam_out_code"));
        assert_eq!(outgoing_secret("код 4839"), Some("scam_out_code"));
        assert_eq!(outgoing_secret("4276 3801 2345 6781"), None, "not a valid card (Luhn)");
        assert_eq!(outgoing_secret("4111 1111 1111 1111"), Some("scam_out_card"));
        assert_eq!(outgoing_secret("abandon ability able about above absent absorb abstract absurd abuse access accident"), Some("scam_out_seed"));
        assert_eq!(outgoing_secret("встретимся в 1900?"), None);
        assert_eq!(outgoing_secret("привет"), None);
        assert_eq!(outgoing_secret("2026"), None, "a year");
    }

    #[test]
    fn programs_as_files() {
        assert!(risky_file("photo.jpg.exe"));
        assert!(risky_file("Invoice.PDF.scr"));
        assert!(!risky_file("song.mp3"));
        assert!(!risky_file("readme"));
    }

    #[test]
    fn strangers_count_more() {
        let t = "Срочно! Вы выиграли приз, заберите его";
        assert_eq!(check(t, false), None);
        assert!(check(t, true).is_some());
    }
}
