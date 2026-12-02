use std::cmp::Ordering;

/// Compares two strings using natural (human numeric) ordering:
/// `"2.jpg" < "10.jpg"`, `"ch1_p2.png" < "ch1_p10.png"`.
/// Ties on leading zeros (`"01"` vs `"1"`) or case are broken deterministically.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ia = a.chars().peekable();
    let mut ib = b.chars().peekable();

    loop {
        match (ia.peek(), ib.peek()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(&ca), Some(&cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let (za, da) = consume_digits(&mut ia);
                let (zb, db) = consume_digits(&mut ib);

                match da.len().cmp(&db.len()) {
                    Ordering::Equal => match da.cmp(&db) {
                        Ordering::Equal => {
                            // Prefer fewer leading zeros first (`1` before `01`) or keep deterministic
                            if za != zb {
                                return za.cmp(&zb);
                            }
                        }
                        non_eq => return non_eq,
                    },
                    non_eq => return non_eq,
                }
            }
            (Some(_), Some(_)) => {
                let ca = ia.next().unwrap();
                let cb = ib.next().unwrap();
                let la = ca.to_ascii_lowercase();
                let lb = cb.to_ascii_lowercase();
                if la != lb {
                    return la.cmp(&lb);
                }
            }
        }
    }
}

fn consume_digits<I>(iter: &mut std::iter::Peekable<I>) -> (usize, String)
where
    I: Iterator<Item = char>,
{
    let mut leading_zeros = 0usize;
    let mut significant = String::new();
    while let Some(&ch) = iter.peek() {
        if !ch.is_ascii_digit() {
            break;
        }
        iter.next();
        if ch == '0' && significant.is_empty() {
            leading_zeros += 1;
        } else {
            significant.push(ch);
        }
    }
    (leading_zeros, significant)
}

/// Normalizes `/` and `\` path separators and compares each directory/file component
/// using `natural_cmp`, ensuring `Ch 2/1.jpg` sorts before `Ch 10/1.jpg` and
/// files directly inside a folder sort consistently relative to subfolders.
pub fn natural_path_cmp(a: &str, b: &str) -> Ordering {
    let segs_a: Vec<&str> = a
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let segs_b: Vec<&str> = b
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();

    for (sa, sb) in segs_a.iter().zip(segs_b.iter()) {
        let ord = natural_cmp(sa, sb);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    segs_a.len().cmp(&segs_b.len()).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_page_numbers_naturally() {
        let mut names = vec!["10.jpg", "2.jpg", "1.jpg", "20.jpg", "03.jpg"];
        names.sort_by(|a, b| natural_path_cmp(a, b));
        assert_eq!(names, vec!["1.jpg", "2.jpg", "03.jpg", "10.jpg", "20.jpg"]);
    }

    #[test]
    fn sorts_nested_chapter_folders_naturally() {
        let mut paths = vec![
            "Chapter 10/01.png",
            "Chapter 2/10.png",
            "Chapter 2/2.png",
            "Chapter 1/1.png",
        ];
        paths.sort_by(|a, b| natural_path_cmp(a, b));
        assert_eq!(
            paths,
            vec![
                "Chapter 1/1.png",
                "Chapter 2/2.png",
                "Chapter 2/10.png",
                "Chapter 10/01.png",
            ]
        );
    }
}
