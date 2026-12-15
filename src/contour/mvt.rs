//! Mapbox Vector Tile encoding (spec 2.1) of one layer of lines, written by
//! hand: the format is a few protobuf messages.

/// A line feature: runs of points in tile coordinates, and integer properties.
pub struct LineFeature {
    pub lines: Vec<Vec<(f64, f64)>>,
    pub properties: Vec<(&'static str, i64)>,
}

pub const EXTENT: u32 = 4096;

/// One layer named `name`; empty when no feature has a line left after
/// rounding to whole tile units.
pub fn encode(name: &str, features: &[LineFeature]) -> Vec<u8> {
    let mut keys: Vec<&str> = Vec::new();
    let mut values: Vec<i64> = Vec::new();
    let mut encoded = Vec::new();
    for feature in features {
        let geometry = geometry(&feature.lines);
        if geometry.is_empty() {
            continue;
        }
        let mut tags = Vec::new();
        for &(key, value) in &feature.properties {
            tags.push(index_of(&mut keys, key));
            tags.push(index_of(&mut values, value));
        }
        let mut message = Vec::new();
        packed(&mut message, 2, &tags);
        field_varint(&mut message, 3, 2); // LINESTRING
        packed(&mut message, 4, &geometry);
        encoded.push(message);
    }
    if encoded.is_empty() {
        return Vec::new();
    }
    let mut layer = Vec::new();
    field_varint(&mut layer, 15, 2); // version
    field_bytes(&mut layer, 1, name.as_bytes());
    for feature in &encoded {
        field_bytes(&mut layer, 2, feature);
    }
    for key in &keys {
        field_bytes(&mut layer, 3, key.as_bytes());
    }
    for &value in &values {
        let mut message = Vec::new();
        field_varint(&mut message, 6, zigzag(value)); // sint_value
        field_bytes(&mut layer, 4, &message);
    }
    field_varint(&mut layer, 5, u64::from(EXTENT));
    let mut tile = Vec::new();
    field_bytes(&mut tile, 3, &layer);
    tile
}

fn index_of<T: PartialEq + Copy>(table: &mut Vec<T>, item: T) -> u32 {
    let at = table
        .iter()
        .position(|known| *known == item)
        .unwrap_or_else(|| {
            table.push(item);
            table.len() - 1
        });
    at as u32
}

/// MoveTo / LineTo commands with zigzag deltas; repeated points are dropped.
fn geometry(lines: &[Vec<(f64, f64)>]) -> Vec<u32> {
    let mut commands = Vec::new();
    let mut cursor = (0i64, 0i64);
    for line in lines {
        let mut points: Vec<(i64, i64)> = line
            .iter()
            .map(|&(x, y)| (x.round() as i64, y.round() as i64))
            .collect();
        points.dedup();
        if points.len() < 2 {
            continue;
        }
        commands.push(command(1, 1));
        push_delta(&mut commands, &mut cursor, points[0]);
        commands.push(command(2, points.len() as u32 - 1));
        for &point in &points[1..] {
            push_delta(&mut commands, &mut cursor, point);
        }
    }
    commands
}

fn command(id: u32, count: u32) -> u32 {
    (count << 3) | id
}

fn push_delta(commands: &mut Vec<u32>, cursor: &mut (i64, i64), point: (i64, i64)) {
    commands.push(zigzag(point.0 - cursor.0) as u32);
    commands.push(zigzag(point.1 - cursor.1) as u32);
    *cursor = point;
}

fn zigzag(n: i64) -> u64 {
    ((n << 1) ^ (n >> 63)) as u64
}

fn varint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn field_varint(out: &mut Vec<u8>, field: u32, value: u64) {
    varint(out, u64::from(field << 3));
    varint(out, value);
}

fn field_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    varint(out, u64::from(field << 3 | 2));
    varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn packed(out: &mut Vec<u8>, field: u32, items: &[u32]) {
    let mut body = Vec::new();
    for &item in items {
        varint(&mut body, u64::from(item));
    }
    field_bytes(out, field, &body);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A decoded feature: geometry type, properties, lines in absolute tile coordinates.
    pub(crate) type Feature = (u64, Vec<(String, i64)>, Vec<Vec<(i64, i64)>>);

    /// A decoded layer: its name, extent and features.
    #[derive(Debug, PartialEq)]
    pub(crate) struct Layer {
        pub name: String,
        pub extent: u64,
        pub features: Vec<Feature>,
    }

    fn read_varint(bytes: &[u8], at: &mut usize) -> u64 {
        let mut n = 0u64;
        let mut shift = 0;
        loop {
            let byte = bytes[*at];
            *at += 1;
            n |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return n;
            }
            shift += 7;
        }
    }

    /// (field, varint value or bytes) pairs of one message.
    fn fields(bytes: &[u8]) -> Vec<(u64, Result<u64, Vec<u8>>)> {
        let mut at = 0;
        let mut out = Vec::new();
        while at < bytes.len() {
            let key = read_varint(bytes, &mut at);
            match key & 7 {
                0 => out.push((key >> 3, Ok(read_varint(bytes, &mut at)))),
                2 => {
                    let len = read_varint(bytes, &mut at) as usize;
                    out.push((key >> 3, Err(bytes[at..at + len].to_vec())));
                    at += len;
                }
                other => panic!("wire type {other}"),
            }
        }
        out
    }

    fn unzigzag(n: u64) -> i64 {
        ((n >> 1) as i64) ^ -((n & 1) as i64)
    }

    fn packed_of(bytes: &[u8]) -> Vec<u64> {
        let mut at = 0;
        let mut out = Vec::new();
        while at < bytes.len() {
            out.push(read_varint(bytes, &mut at));
        }
        out
    }

    /// Reads the only layer of a tile, the way a map renderer would.
    pub(crate) fn decode(tile: &[u8]) -> Layer {
        let mut top = fields(tile);
        let (3, Err(layer)) = top.remove(0) else {
            panic!("a layer expected")
        };
        assert!(top.is_empty(), "one layer expected");
        let (mut name, mut extent) = (String::new(), 0);
        let (mut keys, mut values, mut raw_features) = (Vec::new(), Vec::new(), Vec::new());
        for (field, value) in fields(&layer) {
            match (field, value) {
                (1, Err(b)) => name = String::from_utf8(b).unwrap(),
                (2, Err(b)) => raw_features.push(b),
                (3, Err(b)) => keys.push(String::from_utf8(b).unwrap()),
                (4, Err(b)) => match fields(&b).as_slice() {
                    [(6, Ok(v))] => values.push(unzigzag(*v)),
                    _ => panic!("sint value expected"),
                },
                (5, Ok(v)) => extent = v,
                (15, Ok(2)) => {}
                other => panic!("unexpected layer field {other:?}"),
            }
        }
        let features = raw_features
            .iter()
            .map(|raw| {
                let (mut kind, mut props, mut lines) = (0, Vec::new(), Vec::new());
                for (field, value) in fields(raw) {
                    match (field, value) {
                        (2, Err(b)) => {
                            for pair in packed_of(&b).chunks(2) {
                                props.push((
                                    keys[pair[0] as usize].clone(),
                                    values[pair[1] as usize],
                                ));
                            }
                        }
                        (3, Ok(v)) => kind = v,
                        (4, Err(b)) => {
                            let commands = packed_of(&b);
                            let (mut at, mut cursor) = (0, (0i64, 0i64));
                            while at < commands.len() {
                                let (id, count) = (commands[at] & 7, commands[at] >> 3);
                                at += 1;
                                if id == 1 {
                                    lines.push(Vec::new());
                                }
                                for _ in 0..count {
                                    cursor.0 += unzigzag(commands[at]);
                                    cursor.1 += unzigzag(commands[at + 1]);
                                    at += 2;
                                    lines.last_mut().unwrap().push(cursor);
                                }
                            }
                        }
                        other => panic!("unexpected feature field {other:?}"),
                    }
                }
                (kind, props, lines)
            })
            .collect();
        Layer {
            name,
            extent,
            features,
        }
    }

    #[test]
    fn lines_and_properties_survive_a_round_trip() {
        let features = [
            LineFeature {
                lines: vec![
                    vec![(10.4, 20.0), (10.0, 20.2), (30.0, -5.0)],
                    vec![(4100.0, 7.0), (4000.0, 7.0)],
                    vec![(1.0, 1.0), (1.2, 0.9)],
                ],
                properties: vec![("ele", 1500), ("level", 1)],
            },
            LineFeature {
                lines: vec![vec![(0.0, 0.0), (5.0, 5.0)]],
                properties: vec![("ele", -20), ("level", 0)],
            },
        ];
        let layer = decode(&encode("contours", &features));
        assert_eq!(layer.name, "contours");
        assert_eq!(layer.extent, 4096);
        let s = |k: &str, v| (k.to_owned(), v);
        assert_eq!(
            layer.features,
            [
                (
                    2,
                    vec![s("ele", 1500), s("level", 1)],
                    vec![vec![(10, 20), (30, -5)], vec![(4100, 7), (4000, 7)]]
                ),
                (
                    2,
                    vec![s("ele", -20), s("level", 0)],
                    vec![vec![(0, 0), (5, 5)]]
                ),
            ]
        );
    }

    #[test]
    fn nothing_to_draw_is_an_empty_tile() {
        let dot = LineFeature {
            lines: vec![vec![(3.0, 3.0), (3.1, 3.2)]],
            properties: vec![("ele", 0)],
        };
        assert!(encode("contours", &[dot]).is_empty());
        assert!(encode("contours", &[]).is_empty());
    }
}
