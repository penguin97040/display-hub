//! Custom layout pages: the design the hub stores once, and the figures it fills in.
//!
//! A design is a layout whose words, numbers, bars and colours may name figures, as `{rain}`. A
//! helper sends a flat list of figures, and the hub fills them in when it builds what a display
//! gets, so a display never sees a brace that means anything.

use std::collections::BTreeSet;

use serde_json::Value;

/// A design that has been checked.
#[derive(Clone, Debug, PartialEq)]
pub struct Design(Value);

/// A design with its figures filled in.
#[derive(Clone, Debug, PartialEq)]
pub struct Filled {
    /// The page's `data`, as a display gets it.
    pub data: Value,
    /// Figures the design wants that weren't sent, so they show a dash. A colour isn't listed:
    /// leaving one out is normal.
    pub missing: Vec<String>,
    /// Figures that were sent, but that the design doesn't use.
    pub unused: Vec<String>,
}

/// Checks a design. The error is a sentence saying what is wrong with it.
pub fn check_design(_v: &Value) -> Result<Design, String> {
    // Not written yet.
    Err("Custom layout pages aren't ready yet.".into())
}

impl Design {
    /// The figures the design names.
    pub fn keys(&self) -> BTreeSet<String> {
        // Not written yet.
        BTreeSet::new()
    }

    /// The design as it was given.
    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

/// Fills a flat object of figures into a design. The error is a sentence that names the figure.
pub fn fill(_d: &Design, _figures: &Value) -> Result<Filled, String> {
    // Not written yet.
    Err("Custom layout pages aren't ready yet.".into())
}
