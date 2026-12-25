//! A language's plural rule: the expression in a `.po` file's `Plural-Forms` header.

/// Which form of a text goes with a number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    forms: usize,
    choose: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Expr {
    N,
    Number(u64),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
}

impl Default for Rule {
    /// English's: one, and everything else.
    fn default() -> Self {
        Self {
            forms: 2,
            choose: Expr::Binary("!=", Box::new(Expr::N), Box::new(Expr::Number(1))),
        }
    }
}

/// Operators from the loosest to the tightest; within a level, longer ones first.
const LEVELS: [&[&str]; 5] = [
    &["||"],
    &["&&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["%"],
];

/// Parentheses and `?:` nested deeper than any language's rule are refused.
const MAX_DEPTH: usize = 32;

impl Rule {
    /// Reads "nplurals=2; plural=(n != 1);".
    pub(crate) fn parse(header: &str) -> Option<Self> {
        let mut parts = header.split(';').map(str::trim);
        let forms: usize = parts
            .next()?
            .strip_prefix("nplurals=")?
            .trim()
            .parse()
            .ok()?;
        let source: String = parts
            .next()?
            .strip_prefix("plural=")?
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let mut rest = source.as_str();
        let choose = conditional(&mut rest, 0)?;
        (rest.is_empty() && (1..=8).contains(&forms)).then_some(Self { forms, choose })
    }

    pub(crate) fn form(&self, n: u64) -> usize {
        let form = usize::try_from(self.choose.value(n)).unwrap_or(usize::MAX);
        form.min(self.forms - 1)
    }
}

impl Expr {
    fn value(&self, n: u64) -> u64 {
        match self {
            Self::N => n,
            Self::Number(number) => *number,
            Self::If(test, yes, no) => {
                if test.value(n) == 0 {
                    no.value(n)
                } else {
                    yes.value(n)
                }
            }
            Self::Binary(operator, a, b) => {
                let (a, b) = (a.value(n), b.value(n));
                match *operator {
                    "||" => u64::from(a != 0 || b != 0),
                    "&&" => u64::from(a != 0 && b != 0),
                    "==" => u64::from(a == b),
                    "!=" => u64::from(a != b),
                    "<=" => u64::from(a <= b),
                    ">=" => u64::from(a >= b),
                    "<" => u64::from(a < b),
                    ">" => u64::from(a > b),
                    _ => a.checked_rem(b).unwrap_or(0),
                }
            }
        }
    }
}

fn conditional(rest: &mut &str, depth: usize) -> Option<Expr> {
    if depth > MAX_DEPTH {
        return None;
    }
    let test = binary(rest, 0, depth)?;
    let Some(after) = rest.strip_prefix('?') else {
        return Some(test);
    };
    *rest = after;
    let yes = conditional(rest, depth + 1)?;
    *rest = rest.strip_prefix(':')?;
    let no = conditional(rest, depth + 1)?;
    Some(Expr::If(Box::new(test), Box::new(yes), Box::new(no)))
}

fn binary(rest: &mut &str, level: usize, depth: usize) -> Option<Expr> {
    let Some(operators) = LEVELS.get(level) else {
        return atom(rest, depth);
    };
    let mut left = binary(rest, level + 1, depth)?;
    while let Some(operator) = operators.iter().find(|o| rest.starts_with(**o)) {
        *rest = &rest[operator.len()..];
        let right = binary(rest, level + 1, depth)?;
        left = Expr::Binary(operator, Box::new(left), Box::new(right));
    }
    Some(left)
}

fn atom(rest: &mut &str, depth: usize) -> Option<Expr> {
    if let Some(after) = rest.strip_prefix('(') {
        *rest = after;
        let inner = conditional(rest, depth + 1)?;
        *rest = rest.strip_prefix(')')?;
        return Some(inner);
    }
    if let Some(after) = rest.strip_prefix('n') {
        *rest = after;
        return Some(Expr::N);
    }
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let number = rest[..digits].parse().ok()?;
    *rest = &rest[digits..];
    Some(Expr::Number(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forms(header: &str, numbers: &[u64]) -> Vec<usize> {
        let rule = Rule::parse(header).expect("a rule");
        numbers.iter().map(|n| rule.form(*n)).collect()
    }

    #[test]
    fn languages_choose_their_own_forms() {
        assert_eq!(forms("nplurals=2; plural=(n != 1);", &[0, 1, 2]), [1, 0, 1]);
        assert_eq!(forms("nplurals=2; plural=(n > 1);", &[0, 1, 2]), [0, 0, 1]);
        assert_eq!(forms("nplurals=1; plural=0;", &[0, 1, 9]), [0, 0, 0]);
        let polish = "nplurals=3; plural=(n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2);";
        assert_eq!(forms(polish, &[1, 2, 5, 12, 22, 112]), [0, 1, 2, 2, 1, 2]);
    }

    #[test]
    fn anything_else_is_refused_and_never_panics() {
        for bad in [
            "",
            "nplurals=2;",
            "nplurals=0; plural=0;",
            "nplurals=2; plural=n+1;",
            "nplurals=2; plural=(n;",
        ] {
            assert!(Rule::parse(bad).is_none(), "{bad}");
        }
        let deep = format!(
            "nplurals=2; plural={}n{};",
            "(".repeat(500),
            ")".repeat(500)
        );
        assert!(Rule::parse(&deep).is_none());
        // Past the last form, and a division by zero.
        assert_eq!(forms("nplurals=2; plural=n;", &[7]), [1]);
        assert_eq!(forms("nplurals=2; plural=n%0;", &[7]), [0]);
    }
}
