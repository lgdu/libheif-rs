// SPDX-License-Identifier: LGPL-3.0-or-later
//! Deep clean-aperture fixtures for the independent C++ readers.
use heif_core::{
    DerivedImage,
    DerivedItem::{Coded, Grid, Identity},
    GridTransform::{Crop, Mirror, Rotate},
    ImageIndex, mux_derived,
};
use std::{env, fs, path::Path};

fn main() {
    let args: Vec<_> = env::args().collect();
    let data = fs::read(&args[1]).unwrap();
    let out = Path::new(&args[2]);
    for (name, dx, dy) in [("even", 2, 4), ("odd", 3, 1)] {
        let crop = |left, top, width, height| Crop {
            left,
            top,
            width,
            height,
        };
        let bytes = mux_derived(&[
            Identity {
                input: 2,
                transforms: &[crop(4, 2, 148, 144), Mirror(0)],
            },
            Identity {
                input: 3,
                transforms: &[Rotate(2), crop(2, 2, 156, 150)],
            },
            Grid {
                size: (160, 168),
                inputs: &[4, 4],
                transforms: &[Rotate(1), crop(4, 2, 160, 154)],
            },
            Identity {
                input: 5,
                transforms: &[crop(2, 4, 80, 168), Mirror(1)],
            },
            Grid {
                size: (184, 88),
                inputs: &[6, 6],
                transforms: &[crop(4, 2, 176, 84), Rotate(3)],
            },
            Identity {
                input: 7,
                transforms: &[crop(dx, dy, 92, 88), Mirror(0)],
            },
            Coded(&data),
        ])
        .unwrap();
        let index = ImageIndex::parse(&bytes).unwrap();
        let graph = DerivedImage::parse(&bytes).unwrap();
        assert_eq!(graph.root().display_size, (148, 144));
        for (id, size) in [
            (1, (148, 144)),
            (2, (156, 150)),
            (3, (160, 154)),
            (4, (80, 168)),
            (5, (84, 176)),
            (6, (92, 88)),
        ] {
            let sub = index.selected_derived_image(id).unwrap();
            assert_eq!(sub.root().display_size, size);
        }
        fs::write(out.join(format!("{name}.heif")), bytes).unwrap();
    }
}
