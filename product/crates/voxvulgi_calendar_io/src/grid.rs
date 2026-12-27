use calendar_kit::{gui::View, logic::Day};
use serde::Deserialize;
use serde_json::{json, Value};
use voxvulgi_kernel::{when::is_real_day, SbError};

#[derive(Deserialize)]
pub(crate) struct Input {
    view: String,
    focus: String,
    selected: Option<String>,
    key: Option<String>,
    #[serde(default)]
    shift: bool,
}

fn supported(day: &Day) -> bool {
    is_real_day(day.year as u32 * 10000 + u32::from(day.month) * 100 + u32::from(day.day))
}

pub(crate) fn parse(text: &str) -> Result<Day, SbError> {
    text.parse().ok().filter(supported).ok_or_else(|| {
        SbError::invalid_input("Use a valid YYYY-MM-DD date from 1900 through 2100.")
    })
}

pub(crate) fn render(input: Input) -> Result<Value, SbError> {
    let view = match input.view.as_str() {
        "month" => View::Month,
        "year" => View::Year,
        _ => return Err(SbError::invalid_input("Choose month or year.")),
    };
    let focus = parse(&input.focus)?;
    let selected = input.selected.as_deref().map(parse).transpose()?;
    let focus = input
        .key
        .as_deref()
        .and_then(|key| view.navigate(focus, key, input.shift))
        .filter(supported)
        .unwrap_or(focus);
    let cells: Vec<_> = view.cells(focus, selected.map(|day| (day, day)))
        .into_iter()
        .map(|c| json!({"day":c.day.map(|day| day.to_string()),"tab_stop":c.tab_stop,"selected":c.selected}))
        .collect();
    Ok(json!({"focus":focus.to_string(),"cells":cells}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(input: Value) -> Result<Value, SbError> {
        render(serde_json::from_value(input).unwrap())
    }

    #[test]
    fn wp0382_navigation_keeps_selection_separate() {
        let response = grid(
            json!({"view":"month","focus":"2024-02-28","selected":"2024-02-28","key":"ArrowRight"}),
        )
        .unwrap();
        assert_eq!(response["focus"], "2024-02-29");
        let cells = response["cells"].as_array().unwrap();
        assert!(cells[0]["day"].is_null());
        assert_eq!(cells.iter().filter(|c| c["tab_stop"] == true).count(), 1);
        assert!(cells
            .iter()
            .any(|c| c["selected"] == true && c["day"] == "2024-02-28"));
        let year =
            grid(json!({"view":"year","focus":"2024-02-29","selected":"2024-02-28"})).unwrap();
        assert_eq!(year["cells"].as_array().unwrap().len(), 12);
        assert_eq!(
            year["cells"][1],
            json!({"day":"2024-02-01","tab_stop":true,"selected":true})
        );
        let next = grid(json!({"view":"month","focus":"2024-02-29","key":"PageDown","shift":true}))
            .unwrap();
        assert_eq!(next["focus"], "2025-02-28");
    }

    #[test]
    fn wp0382_host_bounds_apply_to_inputs_and_navigation() {
        for (focus, key) in [("1900-01-01", "ArrowLeft"), ("2100-12-31", "ArrowRight")] {
            assert_eq!(
                grid(json!({"view":"month","focus":focus,"key":key})).unwrap()["focus"],
                focus
            );
        }
        for bad in ["1899-12-31", "2101-01-01", "1900-02-29", "2024-04"] {
            assert!(grid(json!({"view":"year","focus":bad})).is_err());
            assert!(grid(json!({"view":"month","focus":"2024-01-01","selected":bad})).is_err());
        }
        assert!(grid(json!({"view":"week","focus":"2024-01-01"})).is_err());
    }
}
