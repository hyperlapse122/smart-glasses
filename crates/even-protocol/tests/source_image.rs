use even_protocol::g2::image::*;
#[test]
fn bmp_header_palette_orientation_and_odd_row_padding() {
    let wide = build_bmp(4, 2, |x, y| if x == 0 && y == 0 { 15 } else { 0 }).unwrap();
    assert_eq!(&wide[..2], b"BM");
    assert_eq!(wide.len(), 126);
    assert_eq!(wide[122], 0xf0);
    let bmp = build_bmp(3, 3, |x, y| (x + y) as u8).unwrap();
    assert_eq!(bmp.len(), 130);
    for (i, n) in [
        (2, 130u32),
        (10, 118),
        (14, 40),
        (18, 3),
        (22, 3),
        (34, 12),
        (46, 16),
    ] {
        assert_eq!(bmp[i..i + 4], n.to_le_bytes())
    }
    for i in 0..16 {
        let v = i as u8 * 17;
        assert_eq!(bmp[54 + i * 4..58 + i * 4], [v, v, v, 0])
    }
    assert_eq!(bmp[118..122], [0x23, 0x40, 0, 0]);
    assert_eq!(bmp[126..], [0x01, 0x20, 0, 0]);
}
#[test]
fn lens_and_page_tile_layouts_and_fragment_offsets() {
    let lens = Grid::LENS.render(&[u32::MAX; 128], 16, 8).unwrap();
    let page = page_tiles(&[0xff000000], 1, 1).unwrap();
    for (tiles, rows, offset, count) in [(&lens, 144, 0, 6), (&page, 128, 32, 5)] {
        assert_eq!(
            tiles.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t0-0", "t1-0", "t0-1", "t1-1"]
        );
        for (i, t) in tiles.iter().enumerate() {
            assert_eq!(
                (t.x, t.y, t.width, t.height),
                (i as u32 % 2 * 288, offset + i as u32 / 2 * rows, 288, rows)
            );
            assert_eq!(t.bmp.len(), 118 + rows as usize * 144);
            assert_eq!(fragments(&t.id, &t.bmp, 4096).unwrap().len(), count);
        }
    }
    let chunks = fragments("t0-0", &[0; 9000], 3800).unwrap();
    assert_eq!(
        chunks
            .iter()
            .map(|c| (c.offset, c.data.len(), c.is_last))
            .collect::<Vec<_>>(),
        [(0, 3800, false), (3800, 3800, false), (7600, 1400, true)]
    );
    for (name, data) in [("empty", &[][..]), ("one", &[1][..])] {
        assert_eq!(
            fragments(name, data, 4096).unwrap(),
            [Fragment {
                tile_id: name,
                data,
                index: 0,
                offset: 0,
                is_last: true
            }]
        );
    }
    assert!(fragments("bad", &[1], 0).is_err());
}
#[test]
fn validates_dimensions_and_sample_pattern() {
    assert!(build_bmp(0, 1, |_, _| 0).is_err());
    assert!(Grid::LENS.render(&[], 0, 1).is_err());
    assert!(Grid::LENS.render(&[1], 2, 2).is_err());
    assert!(
        Grid {
            tile: (19, 20),
            ..Grid::LENS
        }
        .render(&[1; 4], 2, 2)
        .is_err()
    );
    assert!(
        Grid {
            columns: -1,
            rows: 1,
            ..Grid::LENS
        }
        .render(&[1; 4], 2, 2)
        .is_err()
    );
    let sample = sample_pixels(12, 12).unwrap();
    assert_eq!(sample.len(), 144);
    assert_eq!(sample[0], u32::MAX);
    assert_eq!(
        Grid::LENS
            .render(&sample_pixels(576, 288).unwrap(), 576, 288)
            .unwrap()
            .len(),
        4
    );
}
