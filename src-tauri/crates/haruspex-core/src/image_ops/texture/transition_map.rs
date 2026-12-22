//! The files of a transition set: the sheet, and the JSON map beside it that
//! names each tile's corners for an engine. The asset job and `draw_texture`
//! write the same map.

use serde::Serialize;

use super::transition::TransitionView;

/// The sheet's path and its JSON map's, beside it.
pub fn transition_files(path: &str) -> (String, String) {
    let slash = [path.rfind('/'), path.rfind('\\')]
        .into_iter()
        .flatten()
        .max();
    let stem = match path.rfind('.') {
        Some(dot) if slash.is_none_or(|s| dot > s) => &path[..dot],
        _ => path,
    };
    (path.to_string(), format!("{stem}.json"))
}

/// How a sheet's tiles are ordered, for whoever reads the map.
pub const TRANSITION_ORDER: &str = "NW=1 NE=2 SW=4 SE=8; a set bit is a/solid";

/// One tile of a transition sheet, as its JSON map names it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TransitionTile {
    pub index: u32,
    pub x: u32,
    pub y: u32,
    pub corners: Corners,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Corners {
    pub nw: String,
    pub ne: String,
    pub sw: String,
    pub se: String,
}

/// The JSON written beside a transition sheet, for an engine to read it by.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TransitionMap {
    pub version: u32,
    pub view: TransitionView,
    pub tile_size: u32,
    pub columns: u32,
    pub a: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub b: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap: Option<String>,
    pub order: String,
    pub tiles: Vec<TransitionTile>,
}

/// The map of a sheet: each tile's place and corners, named. `other` is B's
/// name (top), or the cap's (side, optional); a side set's cleared corners
/// are "air".
pub fn transition_map(
    view: TransitionView,
    size: u32,
    a: &str,
    other: Option<&str>,
) -> TransitionMap {
    let off = match view {
        TransitionView::Top => other.unwrap_or("b"),
        TransitionView::Side => "air",
    };
    let name = |bit: u32| if bit != 0 { a } else { off }.to_string();
    TransitionMap {
        version: 1,
        view,
        tile_size: size,
        columns: 4,
        a: a.to_string(),
        b: (view == TransitionView::Top).then(|| off.to_string()),
        cap: match view {
            TransitionView::Side => other.map(String::from),
            TransitionView::Top => None,
        },
        order: TRANSITION_ORDER.to_string(),
        tiles: (0..16)
            .map(|index| TransitionTile {
                index,
                x: (index % 4) * size,
                y: (index / 4) * size,
                corners: Corners {
                    nw: name(index & 1),
                    ne: name(index & 2),
                    sw: name(index & 4),
                    se: name(index & 8),
                },
            })
            .collect(),
    }
}

/// `JSON.stringify(value, null, '\t')`.
pub fn tab_json<T: Serialize>(value: &T) -> Result<String, String> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"\t");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    value.serialize(&mut ser).map_err(|e| e.to_string())?;
    String::from_utf8(out).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_files_put_the_map_beside_the_sheet() {
        let files = |p: &str| transition_files(p);
        assert_eq!(files("t/a.png"), ("t/a.png".into(), "t/a.json".into()));
        assert_eq!(files("t.d/a"), ("t.d/a".into(), "t.d/a.json".into()));
        assert_eq!(files("a\\b.png"), ("a\\b.png".into(), "a\\b.json".into()));
    }

    #[test]
    fn a_map_names_each_tiles_corners() {
        let m = transition_map(TransitionView::Top, 16, "grass", Some("dirt"));
        assert_eq!(m.tiles.len(), 16);
        let t5 = &m.tiles[5];
        assert_eq!((t5.x, t5.y), (16, 16));
        assert_eq!(
            [
                &t5.corners.nw,
                &t5.corners.ne,
                &t5.corners.sw,
                &t5.corners.se
            ],
            ["grass", "dirt", "grass", "dirt"]
        );
        let unnamed = transition_map(TransitionView::Top, 16, "grass", None);
        assert_eq!(unnamed.b.as_deref(), Some("b"));
    }
}
