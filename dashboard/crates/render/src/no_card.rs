//! Outside a browser there is no page and no card: the crate is built
//! there for its tests alone.

use web_sys::HtmlCanvasElement;

use crate::chart::{Drawing, Room};

pub(crate) enum Layer {}

impl Layer {
    pub fn of(_had: Option<Layer>, _before: &HtmlCanvasElement) -> Option<Layer> {
        None
    }

    pub fn take(&mut self, _drawing: &Drawing) -> bool {
        match *self {}
    }

    pub fn draw(
        &mut self,
        _room: &Room,
        _drawing: &Drawing,
        _hues: &[Option<[f32; 3]>],
        _dots: f64,
    ) -> bool {
        match *self {}
    }
}
