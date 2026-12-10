//! Server-authored checked reader for `title.fbs`; no client bindings are copied.
//! All unsafe table reads follow verification of the entire root and its vector.
use flatbuffers::{Follow, ForwardsUOffset, Table, Vector, Verifiable, Verifier, InvalidFlatbuffer};

#[derive(Clone, Copy)]
pub(super) struct Title<'a>(Table<'a>);
impl<'a> Follow<'a> for Title<'a> {
    type Inner = Self;
    unsafe fn follow(buf: &'a [u8], loc: usize) -> Self { Self(unsafe { Table::new(buf, loc) }) }
}
impl Verifiable for Title<'_> {
    fn run_verifier(v: &mut Verifier, pos: usize) -> Result<(), InvalidFlatbuffer> {
        v.visit_table(pos)?.visit_field::<ForwardsUOffset<&str>>("id", 4, true)?
            .visit_field::<ForwardsUOffset<&str>>("localized_name", 6, true)?
            .visit_field::<ForwardsUOffset<&str>>("internal_name", 8, false)?.finish();
        Ok(())
    }
}
impl<'a> Title<'a> {
    pub(super) fn id(self) -> Option<&'a str> { unsafe { self.0.get::<ForwardsUOffset<&str>>(4, None) } }
    pub(super) fn name(self) -> Option<&'a str> { unsafe { self.0.get::<ForwardsUOffset<&str>>(6, None) } }
}
#[derive(Clone, Copy)]
pub(super) struct TitleData<'a>(Table<'a>);
impl<'a> Follow<'a> for TitleData<'a> {
    type Inner = Self;
    unsafe fn follow(buf: &'a [u8], loc: usize) -> Self { Self(unsafe { Table::new(buf, loc) }) }
}
impl Verifiable for TitleData<'_> {
    fn run_verifier(v: &mut Verifier, pos: usize) -> Result<(), InvalidFlatbuffer> {
        v.visit_table(pos)?.visit_field::<ForwardsUOffset<Vector<'_, ForwardsUOffset<Title<'_>>>>>("titles", 4, true)?.finish();
        Ok(())
    }
}
impl<'a> TitleData<'a> {
    pub(super) fn titles(self) -> Option<Vector<'a, ForwardsUOffset<Title<'a>>>> {
        unsafe { self.0.get::<ForwardsUOffset<Vector<'a, ForwardsUOffset<Title<'a>>>>>(4, None) }
    }
}
