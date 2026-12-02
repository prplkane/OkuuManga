pub mod author;
pub mod batch;
pub mod comicinfo;
pub mod filename;
pub mod library;
pub mod network;
pub mod packer;
pub mod providers;

pub use comicinfo::{ComicInfoMetadata, parse_comic_info_xml, read_comic_info_from_path};
pub use filename::{ParsedFilename, parse_manga_filename};
pub use packer::{
    PackingItem, PlannedChapterItem, PlannedVolume, VolumeBoundaryMap, plan_series_volumes,
};
pub use providers::{
    MatchProposal, MetadataCandidate, MetadataError, ONLINE_LOOKUP_NOTICE, OnlineMetadataClient,
    evaluate_match_proposal, parse_anilist_search_json, parse_mangadex_aggregate_json,
    parse_mangadex_search_json,
};
