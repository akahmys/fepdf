use anyhow::{Context, Result};

/// Parses a page range string (e.g. "1-5", "1,3-5", "all") into 0-indexed page indices.
///
/// **A page that is not there is refused by number**, as the operations refuse one: this
/// used to drop it and carry on, so `--pages 12` on a ten-page file did nothing and said
/// it had succeeded, and `0` read as page 1.
pub fn parse_page_range(range_str: &str, max_pages: usize) -> Result<Vec<usize>> {
    if range_str.trim() == "all" {
        return Ok((0..max_pages).collect());
    }
    let page = |text: &str| -> Result<usize> {
        let n: usize = text
            .trim()
            .parse()
            .with_context(|| format!("{text:?} in the page range is not a page number"))?;
        if n == 0 || n > max_pages {
            anyhow::bail!("there is no page {n}: the document has {max_pages}");
        }
        Ok(n - 1)
    };
    let mut pages = Vec::new();
    for part in range_str.split(',') {
        match part.split_once('-') {
            Some((first, last)) => {
                let (start, end) = (page(first)?, page(last)?);
                if start > end {
                    anyhow::bail!("{part:?} runs backwards");
                }
                pages.extend(start..=end);
            }
            None => pages.push(page(part)?),
        }
    }
    pages.sort_unstable();
    pages.dedup();
    Ok(pages)
}

/// Parses a unicode character string (e.g. "A" or "U+6C38").
pub fn parse_unicode(s: &str) -> Result<char> {
    if s.starts_with("U+") || s.starts_with("u+") {
        let hex = &s[2..];
        let val = u32::from_str_radix(hex, 16).with_context(|| "Invalid hex code")?;
        std::char::from_u32(val)
            .ok_or_else(|| anyhow::anyhow!("Invalid unicode scalar: U+{val:04X}"))
    } else if let Some(c) = s.chars().next() {
        Ok(c)
    } else {
        anyhow::bail!(
            "Invalid unicode input. Use single char or U+XXXX format (e.g. 'A' or 'U+6C38')"
        )
    }
}

/// Formats an `Option<T>` into a displayable string or an em dash if absent.
pub fn opt<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "—".to_string(), |v| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_unicode_input() {
        assert_eq!(parse_unicode("A").unwrap(), 'A');
        assert_eq!(parse_unicode("U+6C38").unwrap(), '永');
    }

    #[test]
    fn test_parse_page_range() {
        assert_eq!(parse_page_range("all", 5).unwrap(), vec![0, 1, 2, 3, 4]);
        assert_eq!(parse_page_range("1,3,5", 5).unwrap(), vec![0, 2, 4]);
        assert_eq!(parse_page_range("1-3", 5).unwrap(), vec![0, 1, 2]);
    }

    #[test]
    fn a_page_that_is_not_there_is_refused() {
        for bad in ["0", "6", "2-9", "4-2", "", "1,,2", "x"] {
            assert!(parse_page_range(bad, 5).is_err(), "{bad:?} on five pages");
        }
    }
}
