//! English text with its numbers written as words, for Pocket TTS.
//!
//! It misreads digits: heard back by Cohere's Nano, "$1,299.99" came out as
//! "$2099" and "1,482 files" as "482 files", while the same numbers in words
//! came out right. It also makes a word of letters that aren't one: "ls"
//! became "else". Kokoro needs none of this.

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const SCALES: [(u64, &str); 4] = [
    (1_000_000_000_000, "trillion"),
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1000, "thousand"),
];
/// More digits than this, with no commas, are a number to read out one by
/// one: an account's, not an amount.
const MOST_DIGITS: usize = 6;
/// What comes before a decade: "the 80s", but "wait 80s".
const BEFORE_DECADE: [&str; 12] = [
    "the", "early", "late", "mid", "my", "his", "her", "their", "our", "your", "its", "’",
];
/// Written without a vowel, and still said as a word.
const SAID_AS_WORDS: [&str; 24] = [
    "hm", "hmm", "shh", "psst", "pfft", "nth", "vs", "mr", "mrs", "ms", "dr", "st", "jr", "sr",
    "ft", "lb", "lbs", "kg", "km", "cm", "mm", "ml", "mg", "hrs",
];

/// `text` as Pocket TTS says it right.
pub fn in_words(text: &str) -> String {
    let mut writer = Writer {
        text: text.chars().collect(),
        at: 0,
        out: String::with_capacity(text.len() * 2),
        row: false,
        decade: false,
    };
    while let Some(c) = writer.peek(0) {
        if c.is_ascii_digit() || writer.is_bare_fraction() {
            writer.number();
        } else if c.is_alphabetic() {
            writer.word();
        } else if c == '=' {
            writer.sign(" equals ");
        } else {
            writer.out.push(c);
            writer.at += 1;
        }
    }
    writer.out
}

struct Writer {
    text: Vec<char>,
    at: usize,
    out: String,
    /// The last number is one of several with dashes between them, as in a
    /// date.
    row: bool,
    /// The last number was a decade.
    decade: bool,
}

impl Writer {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.text.get(self.at + ahead).copied()
    }

    fn digit(&self, ahead: usize) -> bool {
        self.peek(ahead).is_some_and(|c| c.is_ascii_digit())
    }

    fn letter(&self, ahead: usize) -> bool {
        self.peek(ahead).is_some_and(char::is_alphabetic)
    }

    /// A sign that is said, and `name` with a space on either side.
    fn sign(&mut self, name: &str) {
        self.at += 1;
        let spaced = self.out.ends_with(' ') || self.out.is_empty();
        let name = if spaced { name.trim_start() } else { name };
        let spaced = self.peek(0) == Some(' ');
        self.out
            .push_str(if spaced { name.trim_end() } else { name });
    }

    /// ".5", which isn't the end of a sentence and a five.
    fn is_bare_fraction(&self) -> bool {
        let before = self.at.checked_sub(1).map(|at| self.text[at]);
        self.peek(0) == Some('.')
            && self.digit(1)
            && !before.is_some_and(|c| c.is_alphanumeric() || c == '.' || c == ')')
    }

    /// The digits from here on.
    fn digits(&mut self) -> String {
        let run: String = self.text[self.at..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        self.at += run.len();
        run
    }

    /// Whether `word` comes next, in any case, and ends there.
    fn next_is(&self, ahead: usize, word: &str) -> bool {
        let n = word.chars().count();
        word.chars().enumerate().all(|(i, w)| {
            self.peek(ahead + i)
                .is_some_and(|c| c.eq_ignore_ascii_case(&w))
        }) && !self.letter(ahead + n)
            && !self.digit(ahead + n)
    }

    /// A word as it is, or letter by letter: the names of commands ("rm").
    fn word(&mut self) {
        let word: String = self.text[self.at..]
            .iter()
            .take_while(|c| c.is_alphabetic())
            .collect();
        let n = word.chars().count();
        self.at += n;
        // The end of "they'll" is no word of its own.
        let after_apostrophe = self.out.ends_with(['\'', '’']);
        let has_no_vowel = word
            .chars()
            .all(|c| c.is_ascii_lowercase() && !"aeiouy".contains(c));
        let letters = (2..=5).contains(&n)
            && has_no_vowel
            && !after_apostrophe
            && !SAID_AS_WORDS.contains(&word.as_str());
        if letters {
            let apart: Vec<String> = word
                .chars()
                .map(|c| c.to_ascii_uppercase().to_string())
                .collect();
            self.out.push_str(&apart.join(" "));
        } else {
            self.out.push_str(&word);
        }
    }

    /// The number here, with what belongs to it: its currency, "%", "th".
    fn number(&mut self) {
        let mut currency = self.out.chars().last().and_then(Currency::of);
        if currency.is_some() {
            self.out.pop();
        }
        let after_letter = self.out.ends_with(char::is_alphabetic);
        if after_letter {
            self.out.push(' ');
        }
        self.minus();

        let mut whole = self.digits();
        let mut commas = false;
        while self.peek(0) == Some(',')
            && (1..=3).all(|i| self.digit(i))
            && !self.digit(4)
            && (commas || whole.len() <= 3)
        {
            commas = true;
            self.at += 1;
            whole.push_str(&self.digits());
        }
        let mut parts = Vec::new();
        while self.peek(0) == Some('.') && self.digit(1) {
            self.at += 1;
            parts.push(self.digits());
        }
        if currency.is_none() {
            currency = self.currency_after();
        }

        let was_decade = std::mem::take(&mut self.decade);
        let said = if let Some(currency) = currency {
            self.money(&currency, &whole, &parts)
        } else if parts.is_empty() && self.is_time(&whole) {
            self.time(&whole)
        } else if parts.is_empty() && self.is_ordinal() {
            self.at += 2;
            ordinal(&whole)
        } else if parts.is_empty() && self.is_decade(&whole, was_decade) {
            self.at += 1;
            self.decade = true;
            plural(&if is_year(&whole) {
                year(&whole)
            } else {
                counted(&whole, false)
            })
        } else {
            let said = if after_letter && whole.len() > 2 {
                with_parts(one_by_one(&whole), &parts)
            } else if parts.is_empty() && !commas && is_year(&whole) {
                year(&whole)
            } else {
                decimal(&whole, commas, &parts)
            };
            said + self.unit(whole == "1" && parts.is_empty())
        };
        self.out.push_str(&said);
        self.dash_to_a_number(&whole, after_letter);
        if self.letter(0) {
            self.out.push(' ');
        }
    }

    /// What comes right after a number and would be lost or misread.
    fn unit(&mut self, one: bool) -> &'static str {
        const UNITS: [(&str, &str, &str); 2] = [
            ("s", " second", " seconds"),
            ("ms", " millisecond", " milliseconds"),
        ];
        if let Some((short, single, many)) = UNITS.into_iter().find(|(s, ..)| self.next_is(0, s)) {
            self.at += short.len();
            return if one { single } else { many };
        }
        let space = usize::from(self.peek(0) == Some(' '));
        let ends = !self.letter(space + 1) && !self.digit(space + 1);
        match self.peek(space) {
            Some('%') if ends => {
                self.at += space + 1;
                " percent"
            }
            Some('°') => {
                self.at += space + 1;
                if one {
                    " degree"
                } else {
                    " degrees"
                }
            }
            _ => "",
        }
    }

    /// "100 €".
    fn currency_after(&mut self) -> Option<Currency> {
        let space = usize::from(self.peek(0) == Some(' '));
        let currency = self.peek(space).and_then(Currency::of)?;
        if self.digit(space + 1) || self.letter(space + 1) {
            return None;
        }
        self.at += space + 1;
        Some(currency)
    }

    /// "3-4" is no "three four", and "1990-2000" no "ninety two thousand".
    fn dash_to_a_number(&mut self, whole: &str, after_letter: bool) {
        let was_row = std::mem::take(&mut self.row);
        if self.peek(0) == Some('/') && self.digit(1) {
            return self.sign(" slash ");
        }
        let dash = self.peek(0);
        let money = usize::from(self.peek(1).and_then(Currency::of).is_some());
        if !matches!(dash, Some('-' | '–')) || !self.digit(1 + money) {
            return;
        }
        self.at += 1;
        let next: String = self.text[self.at + money..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let after = money + next.len();
        self.row =
            was_row || (matches!(self.peek(after), Some('-' | '–')) && self.digit(after + 1));
        // "555-1234" is a telephone's.
        let rises = !(whole.len() == 3 && next.len() == 4)
            && !next.starts_with('0')
            && matches!((whole.parse::<u64>(), next.parse::<u64>()), (Ok(a), Ok(b)) if a <= b);
        let range = !self.row && !after_letter && (dash == Some('–') || rises);
        self.out.push_str(if range { " to " } else { " dash " });
    }

    /// A dash before a number is a minus, unless it joins it to a word.
    fn minus(&mut self) {
        let Some(rest) = self.out.strip_suffix(['-', '−', '–']) else {
            return;
        };
        let joined = |c: char| c.is_alphanumeric() || "-–—)]}%/".contains(c);
        if !rest.ends_with(joined) {
            self.out.truncate(rest.len());
            self.out.push_str("minus ");
        }
    }

    fn is_time(&self, hour: &str) -> bool {
        self.peek(0) == Some(':')
            && self.digit(1)
            && self.digit(2)
            && !self.digit(3)
            && self.peek(1) < Some('6')
            && hour.len() <= 2
            && hour.parse::<u64>().is_ok_and(|h| h < 24)
    }

    fn time(&mut self, hour: &str) -> String {
        self.at += 1;
        let minutes = self.digits();
        let hour = number(hour.parse().unwrap_or_default());
        match minutes.as_bytes() {
            b"00" => {
                let space = usize::from(self.peek(0) == Some(' '));
                let half = ["am", "pm", "a", "p"]
                    .iter()
                    .any(|h| self.next_is(space, h));
                if half {
                    hour
                } else {
                    format!("{hour} o'clock")
                }
            }
            [b'0', ..] => format!("{hour} oh {}", counted(&minutes[1..], false)),
            _ => format!("{hour} {}", counted(&minutes, false)),
        }
    }

    fn is_ordinal(&self) -> bool {
        ["st", "nd", "rd", "th"].iter().any(|e| self.next_is(0, e))
    }

    /// "1990s", and "80s" where it can't be seconds. `after_one`: after a
    /// decade, as in "the 1980s and 90s".
    fn is_decade(&self, digits: &str, after_one: bool) -> bool {
        if !self.next_is(0, "s") || !digits.ends_with('0') {
            return false;
        }
        let before = self.out.trim_end_matches([' ', '-']);
        let word = before
            .rsplit(|c: char| !c.is_alphabetic() && c != '’')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let named = BEFORE_DECADE.contains(&word.as_str())
            || (after_one && ["and", "or", "to"].contains(&word.as_str()));
        is_year(digits) || digits == "2000" || (digits.len() == 2 && digits > "10" && named)
    }

    fn money(&mut self, currency: &Currency, whole: &str, parts: &[String]) -> String {
        let scale = self.scale();
        let Ok(amount) = (if whole.is_empty() { "0" } else { whole }).parse::<u64>() else {
            return format!("{} {}", one_by_one(whole), currency.many);
        };
        let units = |n: u64| if n == 1 { currency.one } else { currency.many };
        match parts {
            [cents] if cents.len() == 2 && scale.is_none() => {
                let cents = cents.parse::<u64>().unwrap_or_default();
                let part = if cents == 1 {
                    currency.cent
                } else {
                    currency.cents
                };
                let part = format!("{} {part}", number(cents));
                match (amount, cents) {
                    (_, 0) => format!("{} {}", number(amount), units(amount)),
                    (0, _) => part,
                    _ => format!("{} {} and {part}", number(amount), units(amount)),
                }
            }
            _ => {
                let said = if parts.is_empty() {
                    number(amount)
                } else {
                    decimal(whole, true, parts)
                };
                match scale {
                    Some(scale) => format!("{said} {scale} {}", currency.many),
                    None if parts.is_empty() => format!("{said} {}", units(amount)),
                    None => format!("{said} {}", currency.many),
                }
            }
        }
    }

    /// "million" after an amount of money, also as "$5M".
    fn scale(&mut self) -> Option<&'static str> {
        const SHORT: [(&str, &str); 4] = [
            ("k", "thousand"),
            ("m", "million"),
            ("b", "billion"),
            ("bn", "billion"),
        ];
        if let Some((short, scale)) = SHORT.into_iter().find(|(s, _)| self.next_is(0, s)) {
            self.at += short.len();
            return Some(scale);
        }
        let (_, scale) = SCALES
            .into_iter()
            .find(|(_, s)| self.peek(0) == Some(' ') && self.next_is(1, s))?;
        self.at += 1 + scale.len();
        Some(scale)
    }
}

struct Currency {
    one: &'static str,
    many: &'static str,
    cent: &'static str,
    cents: &'static str,
}

impl Currency {
    fn of(symbol: char) -> Option<Self> {
        let (one, many, cent, cents) = match symbol {
            '$' => ("dollar", "dollars", "cent", "cents"),
            '€' => ("euro", "euros", "cent", "cents"),
            '£' => ("pound", "pounds", "penny", "pence"),
            '¥' => ("yen", "yen", "sen", "sen"),
            '₹' => ("rupee", "rupees", "paisa", "paise"),
            _ => return None,
        };
        Some(Self {
            one,
            many,
            cent,
            cents,
        })
    }
}

fn number(n: u64) -> String {
    let and_rest = |head: String, rest: u64| match rest {
        0 => head,
        rest => format!("{head} {}", number(rest)),
    };
    match n {
        0..20 => ONES[n as usize].to_string(),
        20..100 => and_rest(TENS[n as usize / 10].to_string(), n % 10),
        100..1000 => and_rest(format!("{} hundred", ONES[n as usize / 100]), n % 100),
        _ => {
            let (size, name) = SCALES
                .into_iter()
                .find(|(size, _)| n >= *size)
                .unwrap_or((1000, "thousand"));
            and_rest(format!("{} {name}", number(n / size)), n % size)
        }
    }
}

fn one_by_one(digits: &str) -> String {
    let said: Vec<&str> = digits
        .bytes()
        .map(|d| ONES[usize::from(d - b'0')])
        .collect();
    said.join(" ")
}

/// A whole number, or a row of digits when it is a name more than an amount.
fn counted(digits: &str, commas: bool) -> String {
    let row = (digits.len() > 1 && digits.starts_with('0')) || digits.len() > MOST_DIGITS;
    match digits.parse() {
        Ok(n) if commas || !row => number(n),
        _ => one_by_one(digits),
    }
}

/// "2.14", and "10.0.0.12" or a version.
fn decimal(whole: &str, commas: bool, parts: &[String]) -> String {
    if whole.is_empty() {
        return with_parts(String::new(), parts).trim_start().to_string();
    }
    with_parts(counted(whole, commas), parts)
}

/// `said`, and what comes after its points.
fn with_parts(said: String, parts: &[String]) -> String {
    let after = |part: &String| match parts {
        [fraction] => one_by_one(fraction),
        _ => counted(part, false),
    };
    parts
        .iter()
        .fold(said, |said, part| format!("{said} point {}", after(part)))
}

fn plural(said: &str) -> String {
    match said.strip_suffix('y') {
        Some(stem) => format!("{stem}ies"),
        None => format!("{said}s"),
    }
}

fn is_year(digits: &str) -> bool {
    digits.len() == 4
        && digits
            .parse::<u64>()
            .is_ok_and(|n| (1100..2100).contains(&n) && !(2000..2010).contains(&n))
}

fn year(digits: &str) -> String {
    let (century, rest) = digits.split_at(2);
    let century = counted(century, false);
    match rest.as_bytes() {
        b"00" => format!("{century} hundred"),
        [b'0', ..] => format!("{century} oh {}", counted(&rest[1..], false)),
        _ => format!("{century} {}", counted(rest, false)),
    }
}

fn ordinal(digits: &str) -> String {
    let said = counted(digits, false);
    let (head, last) = match said.rsplit_once(' ') {
        Some((head, last)) => (format!("{head} "), last),
        None => (String::new(), said.as_str()),
    };
    let last = match last {
        "one" => "first".to_string(),
        "two" => "second".to_string(),
        "three" => "third".to_string(),
        "five" => "fifth".to_string(),
        "eight" => "eighth".to_string(),
        "nine" => "ninth".to_string(),
        "twelve" => "twelfth".to_string(),
        last => match last.strip_suffix('y') {
            Some(stem) => format!("{stem}ieth"),
            None => format!("{last}th"),
        },
    };
    format!("{head}{last}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(cases: &[(&str, &str)]) {
        for (text, said) in cases {
            assert_eq!(in_words(text), *said, "{text}");
        }
    }

    #[test]
    fn amounts_of_money() {
        all(&[
            (
                "It costs $1,299.99.",
                "It costs one thousand two hundred ninety nine dollars and ninety nine cents.",
            ),
            ("$1 or $1.01", "one dollar or one dollar and one cent"),
            ("$0.50 and £0.01", "fifty cents and one penny"),
            ("€20.00.", "twenty euros."),
            ("$3.2 million", "three point two million dollars"),
            ("$5M, $40k", "five million dollars, forty thousand dollars"),
            ("$5 Mondays", "five dollars Mondays"),
            ("-$5", "minus five dollars"),
            ("$.50", "fifty cents"),
            (
                "US$500 or USD1299.99",
                "US five hundred dollars or USD one two nine nine point nine nine",
            ),
            (
                "100 €, 5€ and 20 £.",
                "one hundred euros, five euros and twenty pounds.",
            ),
            ("¥5000", "five thousand yen"),
            ("$10-$20", "ten dollars to twenty dollars"),
            (
                "$999999999999999999999",
                &format!("{} dollars", one_by_one(&"9".repeat(21))),
            ),
        ]);
    }

    #[test]
    fn counts_and_fractions() {
        all(&[
            ("0 of 1,482", "zero of one thousand four hundred eighty two"),
            ("I have 3, 4 or 500.", "I have three, four or five hundred."),
            ("12%, 20 % off", "twelve percent, twenty percent off"),
            (
                "21°C, 5 °F, 90°.",
                "twenty one degrees C, five degrees F, ninety degrees.",
            ),
            ("2.14", "two point one four"),
            ("10.0.0.12", "ten point zero point zero point twelve"),
            ("3,600,000", "three million six hundred thousand"),
            ("8080", "eight thousand eighty"),
            (".5 inches, -.5", "point five inches, minus point five"),
            ("Wait...5. It is so.5", "Wait...five. It is so.five"),
            (
                "4155550199",
                "four one five five five five zero one nine nine",
            ),
            ("007", "zero zero seven"),
            ("99999999999999999999999", &one_by_one(&"9".repeat(23))),
            ("1,2345", "one,two thousand three hundred forty five"),
        ]);
    }

    #[test]
    fn a_dash_before_a_number_is_heard() {
        all(&[
            ("-5 and –18", "minus five and minus eighteen"),
            (
                "\"-5\", x=-5, (-5)",
                "\"minus five\", x equals minus five, (minus five)",
            ),
            ("COVID-19 and GPT-4", "COVID-nineteen and GPT-four"),
            ("3-4 or 10–15%", "three to four or ten to fifteen percent"),
            ("1990-2000", "nineteen ninety to two thousand"),
            (
                "3/4 cup, 2 + 2 = 4",
                "three slash four cup, two + two equals four",
            ),
            ("won 20-7", "won twenty dash seven"),
            (
                "555-1234",
                "five hundred fifty five dash twelve thirty four",
            ),
            (
                "2026-12-26",
                "twenty twenty six dash twelve dash twenty six",
            ),
            (
                "2026-01-02, 3-4",
                "twenty twenty six dash zero one dash zero two, three to four",
            ),
            ("3 - 4", "three - four"),
        ]);
    }

    #[test]
    fn seconds_and_decades() {
        all(&[
            ("sleep 5s", "sleep five seconds"),
            (
                "timeout 30s, 1s, 1.5s",
                "timeout thirty seconds, one second, one point five seconds",
            ),
            ("500ms", "five hundred milliseconds"),
            ("in his mid-30s", "in his mid-thirties"),
            ("the ’80s", "the ’eighties"),
            ("the 2010s, 2000s", "the twenty tens, two thousands"),
        ]);
    }

    #[test]
    fn dates_and_times() {
        all(&[
            ("1908", "nineteen oh eight"),
            ("1900", "nineteen hundred"),
            ("2005", "two thousand five"),
            ("2027.", "twenty twenty seven."),
            ("the 1990s and 80s", "the nineteen nineties and eighties"),
            (
                "April 1st, 12th, 23rd, 30th",
                "April first, twelfth, twenty third, thirtieth",
            ),
            ("7:05, 7:35", "seven oh five, seven thirty five"),
            ("7:00 a.m.", "seven a.m."),
            ("at 9:00.", "at nine o'clock."),
            ("16:9", "sixteen:nine"),
            ("99:99", "ninety nine:ninety nine"),
        ]);
    }

    #[test]
    fn digits_beside_letters() {
        all(&[
            ("gate B12", "gate B twelve"),
            ("2GB", "two GB"),
            ("python3 and H2O", "python three and H two O"),
            ("RTX4090", "RTX four zero nine zero"),
            (
                "v2026.12.1 and v1.2",
                "v two zero two six point twelve point one and v one point two",
            ),
        ]);
    }

    /// "ls" sounded like "else".
    #[test]
    fn letters_that_are_no_word() {
        all(&[
            ("rm dash rf build.", "R M dash R F build."),
            ("ls dash la.", "L S dash la."),
            (
                "They'll say hmm, shh, 5 km.",
                "They'll say hmm, shh, five km.",
            ),
            ("Dr. Schmidt vs. TV", "Dr. Schmidt vs. TV"),
            ("a b c", "a b c"),
        ]);
    }

    #[test]
    fn everything_else_stays() {
        let text = "Ünïcode “quotes”, dashes – and… no numbers at all?";
        assert_eq!(in_words(text), text);
        assert_eq!(in_words(""), "");
    }
}
