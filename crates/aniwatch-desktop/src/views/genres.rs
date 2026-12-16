use smol_str::SmolStr;

/// Canonical `(AniList English key, Russian label)` pairs for genre filtering.
pub const CATALOG_GENRES: [(&str, &str); 18] = [
    ("Action", "Экшен"),
    ("Adventure", "Приключения"),
    ("Comedy", "Комедия"),
    ("Drama", "Драма"),
    ("Ecchi", "Этти"),
    ("Fantasy", "Фэнтези"),
    ("Horror", "Ужасы"),
    ("Mahou Shoujo", "Махо-сёдзё"),
    ("Mecha", "Меха"),
    ("Music", "Музыка"),
    ("Mystery", "Детектив"),
    ("Psychological", "Психологическое"),
    ("Romance", "Романтика"),
    ("Sci-Fi", "Фантастика"),
    ("Slice of Life", "Повседневность"),
    ("Sports", "Спорт"),
    ("Supernatural", "Сверхъестественное"),
    ("Thriller", "Триллер"),
];

#[must_use]
pub fn genre_label_ru(raw: &str) -> SmolStr {
    for &(en, ru) in &CATALOG_GENRES {
        if en == raw {
            return SmolStr::new_static(ru);
        }
    }
    if raw == "Hentai" {
        return SmolStr::new_static("Хентай");
    }
    SmolStr::new(raw)
}
