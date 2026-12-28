//! What each version brings, told once to the user after an update.

pub type Note = (&'static str, &'static [&'static str]);

/// The latest first.
pub const NOTES: &[Note] = &[
    (
        "0.8.0",
        &[
            "Tes clips Medal peuvent rejoindre Replik, avec leur jeu, leur date et leur titre : Réglages, partie Clips Medal.",
            "Le message et le son arrivent dès que tu appuies, sans attendre que le clip soit écrit.",
            "Tu peux choisir ton micro dans Réglages, partie Son. S'il est débranché puis rebranché, Replik le retrouve.",
        ],
    ),
    (
        "0.7.0",
        &[
            "Teste ton micro dans les réglages : parle, puis réécoute ce que tes clips garderont.",
            "Une jauge montre ta voix en direct, pour régler à partir de quand le micro se coupe.",
            "Cette fenêtre te dit ce qui change à chaque mise à jour.",
        ],
    ),
    (
        "0.6.0",
        &[
            "Le bruit de fond de ton micro peut être enlevé : souffle, ventilateur, clavier.",
            "Ton micro peut se couper tout seul quand tu ne parles pas.",
            "Les deux s'activent dans Réglages, partie Son.",
        ],
    ),
];

fn number(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim().split('.').map(|p| p.parse().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// Everything that came after this version.
pub fn since(version: &str) -> &'static [Note] {
    let Some(before) = number(version) else { return &NOTES[..1] };
    let new = NOTES.iter().take_while(|n| number(n.0) > Some(before)).count();
    &NOTES[..new]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_version_says_what_is_new() {
        assert_eq!(NOTES[0].0, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn nothing_is_missed_nor_told_twice() {
        assert!(NOTES.is_sorted_by(|a, b| number(a.0) > number(b.0)));
        assert_eq!(since(NOTES[0].0).len(), 0);
        assert_eq!(since("0.5.1").len(), NOTES.len());
        assert_eq!(since("0.6.0").last().unwrap().0, "0.7.0");
        assert_eq!(since("0.7.0").len(), NOTES.len() - 2);
        assert_eq!(since("abîmé").len(), 1);
    }
}
