use std::borrow::Cow;

use serde::Deserialize;

// --- Zero-copy / borrowing GraphQL JSON decoders ---

#[derive(Deserialize)]
pub(super) struct GqlEnvelope<'a, T> {
    pub(super) data: Option<T>,
    #[serde(default, borrow)]
    pub(super) errors: Vec<GqlErrorItem<'a>>,
}

#[derive(Deserialize)]
pub(super) struct GqlErrorItem<'a> {
    #[serde(borrow)]
    pub(super) message: Cow<'a, str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawPageInfo {
    #[serde(default)]
    pub(super) has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawMediaPage<'a> {
    pub(super) page_info: Option<RawPageInfo>,
    #[serde(default, borrow)]
    pub(super) media: Vec<RawMedia<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawTitle<'a> {
    #[serde(borrow)]
    pub(super) romaji: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) english: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) native: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawCoverImage<'a> {
    #[serde(borrow)]
    pub(super) medium: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) large: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) extra_large: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawMedia<'a> {
    pub(super) id: u32,
    pub(super) id_mal: Option<u32>,
    #[serde(borrow)]
    pub(super) title: Option<RawTitle<'a>>,
    #[serde(borrow)]
    pub(super) cover_image: Option<RawCoverImage<'a>>,
    #[serde(default, borrow)]
    pub(super) genres: Vec<Cow<'a, str>>,
    pub(super) episodes: Option<u16>,
    pub(super) season_year: Option<u16>,
    pub(super) average_score: Option<u16>,
    #[serde(borrow)]
    pub(super) format: Option<Cow<'a, str>>,
    // Detail-only or studio-media optional fields:
    #[serde(rename = "type", borrow)]
    pub(super) media_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) banner_image: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) description: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) studios: Option<RawStudioConn<'a>>,
    #[serde(default, borrow)]
    pub(super) tags: Vec<RawTag<'a>>,
    pub(super) duration: Option<u16>,
    #[serde(borrow)]
    pub(super) season: Option<Cow<'a, str>>,
    #[serde(default)]
    pub(super) is_adult: bool,
    #[serde(default, borrow)]
    pub(super) relations: Option<RawRelationsConn<'a>>,
    #[serde(default, borrow)]
    pub(super) characters: Option<RawCharactersConn<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawRelationsConn<'a> {
    #[serde(default, borrow)]
    pub(super) edges: Vec<RawRelationEdge<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawRelationEdge<'a> {
    #[serde(borrow)]
    pub(super) relation_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) node: Option<RawRelationNode<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawRelationNode<'a> {
    pub(super) id: u32,
    pub(super) id_mal: Option<u32>,
    #[serde(rename = "type", borrow)]
    pub(super) media_type: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) title: Option<RawTitle<'a>>,
    #[serde(borrow)]
    pub(super) cover_image: Option<RawCoverImage<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawCharactersConn<'a> {
    #[serde(default, borrow)]
    pub(super) edges: Vec<RawCharacterEdge<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawCharacterEdge<'a> {
    #[serde(borrow)]
    pub(super) role: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) node: Option<RawCharacterNode<'a>>,
    #[serde(default, borrow)]
    pub(super) voice_actors: Vec<RawVoiceActor<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawCharacterNode<'a> {
    #[serde(borrow)]
    pub(super) name: Option<RawPersonName<'a>>,
    #[serde(borrow)]
    pub(super) image: Option<RawCharImage<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawPersonName<'a> {
    #[serde(borrow)]
    pub(super) full: Option<Cow<'a, str>>,
    #[serde(borrow)]
    pub(super) native: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
pub(super) struct RawCharImage<'a> {
    #[serde(borrow)]
    pub(super) medium: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
pub(super) struct RawVoiceActor<'a> {
    #[serde(borrow)]
    pub(super) name: Option<RawPersonName<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawStudioConn<'a> {
    #[serde(default, borrow)]
    pub(super) nodes: Vec<RawStudio<'a>>,
}

#[derive(Deserialize)]
pub(super) struct RawStudio<'a> {
    #[serde(borrow)]
    pub(super) name: Cow<'a, str>,
}

#[derive(Deserialize)]
pub(super) struct RawTag<'a> {
    #[serde(borrow)]
    pub(super) name: Cow<'a, str>,
}
