//! `ID_Start` and `ID_Continue` of the latest Unicode version, with the interface of
//! `unicode-id-start`.

/// Whether a character can start an identifier.
#[inline]
#[must_use]
pub fn is_id_start(ch: char) -> bool {
    if ch.is_ascii() {
        ch.is_ascii_alphabetic()
    } else {
        is_id_start_unicode(ch)
    }
}

/// [`is_id_start`] of a character that isn't ASCII.
#[inline]
#[must_use]
pub fn is_id_start_unicode(ch: char) -> bool {
    unicode_ident::is_xid_start(ch)
        || changes(ch)
        || matches!(ch, '\u{e33}' | '\u{eb3}' | '\u{ff9e}'..='\u{ff9f}')
}

/// Whether a character can be in an identifier.
#[inline]
#[must_use]
pub fn is_id_continue(ch: char) -> bool {
    if ch.is_ascii() {
        ch.is_ascii_alphanumeric() || ch == '_'
    } else {
        is_id_continue_unicode(ch)
    }
}

/// [`is_id_continue`] of a character that isn't ASCII.
#[inline]
#[must_use]
pub fn is_id_continue_unicode(ch: char) -> bool {
    unicode_ident::is_xid_continue(ch) || changes(ch)
}

/// What `XID_Start` and `XID_Continue` leave out, as its NFKC form isn't an identifier (UAX #31
/// §5.1). Unicode's stability policy keeps this list as it is.
const fn changes(ch: char) -> bool {
    matches!(
        ch,
        '\u{37a}'
            | '\u{309b}'..='\u{309c}'
            | '\u{fc5e}'..='\u{fc63}'
            | '\u{fdfa}'..='\u{fdfb}'
            | '\u{fe70}'
            | '\u{fe72}'
            | '\u{fe74}'
            | '\u{fe76}'
            | '\u{fe78}'
            | '\u{fe7a}'
            | '\u{fe7c}'
            | '\u{fe7e}'
    )
}
