//! Soft masks (ISO 32000-2 §11.6.5): a group whose opacity, or brightness, decides how much of
//! everything painted shows. One is drawn when something is first painted through it, over what the
//! clip then shows, and becomes part of the clip.

use std::cell::OnceCell;
use std::rc::Rc;

use mainsheet_color::function::Function;
use mainsheet_pdf_syntax::{Dict, Object, Ref};
use mainsheet_raster::{
    Clip, Exhausted, FillRule, Group, Inside, Path, Rgb, Transform, clip_to_mask, visible_area,
};

use super::{Form, GState, Interp, MAX_FORM_DEPTH};
use crate::colour::{Functions, Space};
use crate::features::{Feature, Features};
use crate::resources::Resources;

/// What a mask makes of each level of the group's opacity or brightness.
type Levels = [u8; 256];

/// A soft-mask dictionary, as a graphics state parameter dictionary names it: read when needed.
#[derive(Debug)]
pub(crate) struct MaskSource {
    dict: Dict,
    read: OnceCell<Option<Rc<Mask>>>,
}

#[derive(Debug)]
struct Mask {
    key: Ref,
    form: Rc<Form>,
    /// For a luminosity mask, the colour its group is painted over (`/BC`).
    paper: Option<Rgb>,
    levels: Box<Levels>,
}

/// What a graphics state parameter dictionary says of the soft mask.
#[derive(Debug)]
pub(super) enum Setting {
    Off,
    On(Rc<MaskSource>),
}

/// A soft mask as it was set: with the transform its group is drawn through.
#[derive(Debug, Clone)]
pub(super) struct SoftMask {
    pub(super) source: Rc<MaskSource>,
    pub(super) ctm: Transform,
}

impl MaskSource {
    pub(super) fn new(dict: Dict) -> Self {
        Self { dict, read: OnceCell::new() }
    }
}

impl Interp<'_, '_, '_> {
    /// What painting is seen through: the clip, and the soft mask if there is one.
    pub(super) fn seen(&mut self) -> Result<Clip, Exhausted> {
        let Some(mask) = self.gs.mask.clone() else { return Ok(self.gs.clip.clone()) };
        if let Some(clip) = &self.gs.masked {
            return Ok(clip.clone());
        }
        let clip = self.masked(&mask)?;
        self.gs.masked = Some(clip.clone());
        Ok(clip)
    }

    /// The clip narrowed by `mask`. One that cannot be drawn hides nothing, as in `PDFium`.
    fn masked(&mut self, mask: &SoftMask) -> Result<Clip, Exhausted> {
        let clip = self.gs.clip.clone();
        if visible_area(&self.pixmap, &Inside::Clip, &clip, &mut self.budget)?.is_none() {
            return Ok(clip);
        }
        let read = if let Some(read) = mask.source.read.get() {
            read.clone()
        } else {
            let read = self.read_mask(&mask.source.dict)?.map(Rc::new);
            let _first = mask.source.read.set(read.clone());
            read
        };
        let Some(read) =
            read.filter(|m| self.forms.len() < MAX_FORM_DEPTH && !self.forms.contains(&m.key))
        else {
            self.features.add(Feature::Damaged);
            return Ok(clip);
        };
        let ctm = read.form.matrix.then(&mask.ctm);
        let mut bbox = Path::new();
        let inside = match read.form.bbox {
            Some([x0, y0, x1, y1]) => {
                bbox.rect(x0, y0, x1 - x0, y1 - y0);
                Inside::Fill { path: &bbox, ctm: &ctm, rule: FillRule::NonZero }
            }
            None => Inside::Clip,
        };
        let layer = match visible_area(&self.pixmap, &inside, &clip, &mut self.budget)? {
            None => None,
            Some(area) => {
                let knockout = read.form.group.is_some_and(|g| g.knockout);
                self.cover(area, Group { isolated: true, knockout })?;
                let empty = Rc::new(Resources::default());
                let drawn = self.aside(GState::new(mask.ctm), false, |interp| {
                    interp.draw_form(read.key, &read.form, &empty)
                });
                let layer = self.lift();
                drawn?;
                layer
            }
        };
        let (paper, levels) = (read.paper, &read.levels);
        clip_to_mask(&self.pixmap, &clip, layer.as_ref(), paper, levels, &mut self.budget)
    }

    fn read_mask(&mut self, dict: &Dict) -> Result<Option<Mask>, Exhausted> {
        let Some(Object::Ref(key)) = dict.get(b"G") else { return Ok(None) };
        let Ok(Object::Stream(stream)) = self.doc.resolve(&Object::Ref(*key)) else {
            return Ok(None);
        };
        let form = self.form(&stream)?;
        let get = |key: &[u8]| dict.get(key).and_then(|v| self.doc.resolve(v).ok());
        let luminosity = get(b"S").and_then(|s| s.as_name().map(|n| n != b"Alpha")).unwrap_or(true);
        let (backdrop, transfer) = (get(b"BC"), get(b"TR"));
        let nothing = Resources::default();
        let paper = if luminosity {
            let space = stream.dict.get(b"Group").and_then(|g| self.doc.resolve(g).ok());
            let space = space.as_ref().and_then(Object::as_dict).and_then(|g| g.get(b"CS"));
            Some(match (backdrop.as_ref().and_then(super::number_array), space) {
                (Some(comps), Some(space)) => {
                    let mut features = Features::default();
                    let space = Space::parse(space, &mut (self.doc, &nothing), &mut features);
                    self.budget.spend(space.read_cost())?;
                    space.convert(&comps).unwrap_or(Rgb::BLACK)
                }
                _ => Rgb::BLACK,
            })
        } else {
            None
        };
        let mut levels: Box<Levels> = Box::new([0; 256]);
        for (level, slot) in (0..=u8::MAX).zip(levels.iter_mut()) {
            *slot = level;
        }
        if let (Some(Object::Dict(_) | Object::Stream(_)), Some(node)) =
            (&transfer, dict.get(b"TR"))
        {
            let lookup = &mut (self.doc, &nothing);
            if let Some(function) = Function::build(&mut Functions(lookup), node) {
                self.budget.spend_usize(function.data_len())?;
                for slot in &mut *levels {
                    self.budget.spend(function.cost())?;
                    let out = function.eval(&[f32::from(*slot) / 255.0]).unwrap_or_default();
                    let v = f64::from(out.first().copied().unwrap_or(0.0)) * 255.0;
                    *slot = u8::try_from(super::whole(v + 0.5, 0, 255)).unwrap_or(u8::MAX);
                }
            }
        }
        Ok(Some(Mask { key: *key, form, paper, levels }))
    }
}
