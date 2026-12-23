//! What a paste puts on the clipboard.
use crate::store::{Formats, Store, text_formats, text_of};
use crate::transform;

/// What to put on the clipboard for a paste of `ids`.
pub fn compose(
    store: &Store,
    ids: &[i64],
    plain: bool,
    transform_name: Option<&str>,
) -> crate::store::Result<Option<Formats>> {
    let (formats, text) = match ids {
        [] => return Ok(None),
        [one] => {
            let formats = store.formats(*one)?;
            if formats.is_empty() {
                return Ok(None);
            }
            let text = text_of(&formats);
            (formats, text)
        }
        many => {
            let mut parts = Vec::new();
            for id in many {
                if let Some(clip) = store.get(*id)?.filter(|c| !c.text.is_empty()) {
                    parts.push(clip.text);
                }
            }
            if parts.is_empty() {
                return Ok(None); // never paste an empty clipboard
            }
            let text = parts.join("\n");
            (text_formats(&text), text)
        }
    };
    if (plain || transform_name.is_some()) && !text.is_empty() {
        let text = transform_name
            .and_then(|n| transform::apply(n, &text))
            .unwrap_or(text);
        return Ok(Some(text_formats(&text)));
    }
    Ok(Some(formats))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_paste_content() {
        let store = Store::memory().unwrap();
        let mut rich = text_formats("Halo");
        rich.insert("text/html".into(), b"<b>Halo</b>".to_vec());
        let a = store.add_at(&rich, 1.0).unwrap().unwrap();
        let b = store.add_at(&text_formats("Dunia"), 2.0).unwrap().unwrap();
        let image = Formats::from([("image/png".to_string(), vec![1])]);
        let c = store.add_at(&image, 3.0).unwrap().unwrap();
        let get = |ids: &[i64], plain, t| compose(&store, ids, plain, t).unwrap();
        assert_eq!(get(&[a], false, None), Some(rich));
        assert_eq!(get(&[a], true, None), Some(text_formats("Halo")));
        assert_eq!(
            get(&[a], false, Some("HURUF BESAR")),
            Some(text_formats("HALO"))
        );
        assert_eq!(get(&[a, b], false, None), Some(text_formats("Halo\nDunia")));
        assert_eq!(get(&[c], true, None), Some(image));
        assert_eq!(get(&[c, c], false, None), None);
        assert_eq!(get(&[999], false, None), None);
        assert_eq!(get(&[], false, None), None);
    }
}
