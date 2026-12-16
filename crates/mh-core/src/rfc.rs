//! Validación sintáctica de RFC (no consulta al SAT).

/// RFC de persona moral (12) o física (13). Solo estructura y fecha.
pub fn is_valid_rfc(rfc: &str) -> bool {
    let b: Vec<char> = rfc.chars().collect();
    let letters = match b.len() {
        12 => 3,
        13 => 4,
        _ => return false,
    };
    let is_letter = |c: char| c.is_ascii_uppercase() || c == 'Ñ' || c == '&';
    if !b[..letters].iter().all(|&c| is_letter(c)) {
        return false;
    }
    let date = &b[letters..letters + 6];
    if !date.iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let num = |i: usize| (date[i] as u32 - '0' as u32) * 10 + (date[i + 1] as u32 - '0' as u32);
    let (mm, dd) = (num(2), num(4));
    if !(1..=12).contains(&mm) || !(1..=31).contains(&dd) {
        return false;
    }
    b[letters + 6..]
        .iter()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::is_valid_rfc;

    #[test]
    fn valid_and_invalid() {
        assert!(is_valid_rfc("MSE200101AB1")); // moral ficticia
        assert!(is_valid_rfc("GOVM900215XY9")); // física ficticia
        assert!(!is_valid_rfc("MSE201301AB1")); // mes 13
        assert!(!is_valid_rfc("mse200101ab1")); // minúsculas
        assert!(!is_valid_rfc("MSE200101AB")); // corto
    }
}
