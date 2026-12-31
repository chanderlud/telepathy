//! Turns the error of a prediction into a residual of one to eight bits, and back.

mod dequant_table;
mod quant_table;
mod residual_size;

pub use dequant_table::SeaDequantTab;
pub use quant_table::{SeaQuantTab, sea_div};
pub use residual_size::SeaResidualSize;

#[cfg(test)]
mod tests;
