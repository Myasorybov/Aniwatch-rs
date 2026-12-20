use aniwatch_types::{MediaFormat, MediaSeason};

macro_rules! with_card_fragment {
    ($query:literal) => {
        concat!(
            $query,
            r#"
fragment CardFields on Media {
  id
  idMal
  title { romaji english native }
  coverImage { medium large extraLarge }
  genres
  episodes
  seasonYear
  averageScore
  format
}
"#
        )
    };
}

pub(super) const HOME_SHELVES_QUERY: &str = with_card_fragment!(
    r#"
query HomeShelves($season: MediaSeason, $seasonYear: Int, $perPage: Int, $isAdult: Boolean) {
  trending: Page(page: 1, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, sort: TRENDING_DESC, isAdult: $isAdult) {
      ...CardFields
    }
  }
  seasonal: Page(page: 1, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, season: $season, seasonYear: $seasonYear, sort: POPULARITY_DESC, isAdult: $isAdult) {
      ...CardFields
    }
  }
  popular: Page(page: 1, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(type: ANIME, sort: SCORE_DESC, isAdult: $isAdult) {
      ...CardFields
    }
  }
}
"#
);

pub(super) const SEARCH_QUERY: &str = with_card_fragment!(
    r#"
query SearchAnime(
  $search: String,
  $format: MediaFormat,
  $season: MediaSeason,
  $seasonYear: Int,
  $genreIn: [String],
  $isAdult: Boolean,
  $sort: [MediaSort],
  $page: Int,
  $perPage: Int
) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(
      type: ANIME,
      search: $search,
      format: $format,
      season: $season,
      seasonYear: $seasonYear,
      genre_in: $genreIn,
      isAdult: $isAdult,
      sort: $sort
    ) {
      ...CardFields
    }
  }
}
"#
);

pub(super) const SEARCH_BY_IDS_QUERY: &str = with_card_fragment!(
    r#"
query SearchAnimeByIds(
  $idIn: [Int],
  $idMalIn: [Int],
  $format: MediaFormat,
  $season: MediaSeason,
  $seasonYear: Int,
  $genreIn: [String],
  $isAdult: Boolean,
  $sort: [MediaSort],
  $page: Int,
  $perPage: Int
) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    media(
      type: ANIME,
      id_in: $idIn,
      idMal_in: $idMalIn,
      format: $format,
      season: $season,
      seasonYear: $seasonYear,
      genre_in: $genreIn,
      isAdult: $isAdult,
      sort: $sort
    ) {
      ...CardFields
    }
  }
}
"#
);

pub(super) const MEDIA_DETAIL_QUERY: &str = with_card_fragment!(
    r#"
query MediaDetail($id: Int!) {
  Media(id: $id, type: ANIME) {
    ...CardFields
    bannerImage
    description(asHtml: false)
    studios(isMain: true) {
      nodes { name }
    }
    tags { name rank }
    duration
    season
    isAdult
    relations {
      edges {
        relationType(version: 2)
        node {
          id
          idMal
          type
          title { romaji english native }
          coverImage { medium large extraLarge }
        }
      }
    }
    characters(sort: ROLE, perPage: 12) {
      edges {
        role
        node {
          name { full native }
          image { medium }
        }
        voiceActors(language: JAPANESE, sort: RELEVANCE) {
          name { full }
        }
      }
    }
  }
}
"#
);

pub(super) const MEDIA_DETAILS_BATCH_QUERY: &str = with_card_fragment!(
    r#"
query MediaDetailsBatch($idIn: [Int!], $perPage: Int!) {
  Page(page: 1, perPage: $perPage) {
    media(id_in: $idIn, type: ANIME) {
      ...CardFields
      bannerImage
      description(asHtml: false)
      studios(isMain: true) {
        nodes { name }
      }
      tags { name rank }
      duration
      season
      isAdult
      relations {
        edges {
          relationType(version: 2)
          node {
            id
            idMal
            type
            title { romaji english native }
            coverImage { medium large extraLarge }
          }
        }
      }
      characters(sort: ROLE, perPage: 12) {
        edges {
          role
          node {
            name { full native }
            image { medium }
          }
          voiceActors(language: JAPANESE, sort: RELEVANCE) {
            name { full }
          }
        }
      }
    }
  }
}
"#
);

pub(super) const FIND_STUDIO_QUERY: &str = r#"
query FindStudio($search: String) {
  Page(page: 1, perPage: 10) {
    studios(search: $search, sort: [SEARCH_MATCH]) {
      id
      name
      isAnimationStudio
    }
  }
}
"#;

pub(super) const STUDIO_MEDIA_QUERY: &str = with_card_fragment!(
    r#"
query StudioMedia($id: Int!, $sort: [MediaSort], $page: Int, $perPage: Int) {
  Studio(id: $id) {
    id
    name
    media(sort: $sort, isMain: true, page: $page, perPage: $perPage) {
      pageInfo { hasNextPage }
      nodes {
        ...CardFields
        type
        season
        isAdult
      }
    }
  }
}
"#
);

pub(super) const AIRING_SCHEDULE_QUERY: &str = r#"
query AiringSchedule($from: Int, $to: Int, $page: Int, $perPage: Int) {
  Page(page: $page, perPage: $perPage) {
    pageInfo { hasNextPage }
    airingSchedules(airingAt_greater: $from, airingAt_lesser: $to, sort: TIME) {
      episode
      airingAt
      media {
        id
        isAdult
        title { romaji english native }
        coverImage { medium }
      }
    }
  }
}
"#;

pub(super) const fn season_to_gql(season: MediaSeason) -> &'static str {
    match season {
        MediaSeason::Winter => "WINTER",
        MediaSeason::Spring => "SPRING",
        MediaSeason::Summer => "SUMMER",
        MediaSeason::Fall => "FALL",
    }
}

pub(super) const fn format_to_gql(format: MediaFormat) -> Option<&'static str> {
    match format {
        MediaFormat::Tv => Some("TV"),
        MediaFormat::TvShort => Some("TV_SHORT"),
        MediaFormat::Movie => Some("MOVIE"),
        MediaFormat::Special => Some("SPECIAL"),
        MediaFormat::Ova => Some("OVA"),
        MediaFormat::Ona => Some("ONA"),
        MediaFormat::Music => Some("MUSIC"),
        MediaFormat::Unknown => None,
    }
}
