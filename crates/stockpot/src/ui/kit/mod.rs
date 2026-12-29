//! What every page is built from, so that they all move and look alike:
//! a list with a cursor, a line of text, text to read, a plan to tick,
//! pages side by side, and something looked up in the background.

pub(super) mod draw;
pub(super) mod input;
pub(super) mod pager;
pub(super) mod plan;
pub(super) mod rows;
pub(super) mod sections;
pub(super) mod task;
pub(super) mod text;
