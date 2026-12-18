
// ---- appended by tools/golden-gen/run.sh: `DictIndex::from_table`, verbatim from
// research/compression-2026-12-17/pocdictidx/simdlz/src/enc.rs (POC dictidx).
impl DictIndex {
    pub fn from_table(dict: &[u8], tab: Vec<u32>) -> DictIndex {
        assert!(dict.len() <= 65535 && tab.len() == 1 << IX_BITS);
        let n = dict.len();
        let mut d = Vec::with_capacity(n + DPAD);
        d.extend_from_slice(dict);
        d.resize(n + DPAD, 0);
        DictIndex { d, n, tab }
    }
}
