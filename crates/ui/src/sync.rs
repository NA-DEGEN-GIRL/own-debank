//! Updates the list in place: untouched rows keep their item and the scroll position holds.
use crate::Row;
use slint::{Model, VecModel};
use std::collections::HashSet;

pub fn sync(model: &VecModel<Row>, new: Vec<Row>) {
    let wanted: HashSet<_> = new.iter().map(|r| r.id.clone()).collect();
    // Ids as they stand in the model: reading a row from it copies the whole row.
    let mut ids: Vec<_> = model.iter().map(|r| r.id).collect();
    for i in (0..ids.len()).rev() {
        if !wanted.contains(&ids[i]) {
            model.remove(i);
            ids.remove(i);
        }
    }
    let kept: HashSet<_> = ids.iter().cloned().collect();
    for (i, row) in new.into_iter().enumerate() {
        if ids.get(i) == Some(&row.id) {
            if model.row_data(i).as_ref() != Some(&row) {
                model.set_row_data(i, row);
            }
            continue;
        }
        // Moved or new. A moved row leaves its old place further down.
        if kept.contains(&row.id) && let Some(j) = (i + 1..ids.len()).find(|j| ids[*j] == row.id) {
            model.remove(j);
            ids.remove(j);
        }
        ids.insert(i, row.id.clone());
        model.insert(i, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows(ids: &[&str]) -> Vec<Row> {
        ids.iter().map(|i| Row { id: (*i).into(), ..Default::default() }).collect()
    }
    #[test]
    fn follows_any_change() {
        let m = VecModel::from(rows(&["a", "b", "c", "d"]));
        for want in [&["a", "c", "b", "d"][..], &["d", "x", "a"], &["x"], &[], &["a", "b"], &["b", "a", "c"]] {
            sync(&m, rows(want));
            let got: Vec<_> = m.iter().map(|r| r.id.to_string()).collect();
            assert_eq!(got, want);
        }
    }
}
