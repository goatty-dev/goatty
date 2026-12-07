//! The order modules appear in (`prompt.order`). Starship's own order
//! unless the user moves modules; a moved module keeps its followers (git
//! status with the branch) with it.

use super::{MODULES, Module, PromptSettings, Side, default_side, module};

impl PromptSettings {
    /// Every module, in the order the prompt draws them: the ones in
    /// [`order`](Self::order) as listed, each of the others right after the
    /// module before it in Starship's order.
    pub fn ordered(&self) -> Vec<&'static Module> {
        let mut out: Vec<&'static Module> = Vec::with_capacity(MODULES.len());
        for m in self.order.iter().filter_map(|id| module(id)) {
            if !out.contains(&m) {
                out.push(m);
            }
        }
        if out.is_empty() {
            return MODULES.iter().collect();
        }
        let mut at = 0;
        for m in MODULES {
            match out.iter().position(|x| *x == m) {
                Some(i) => at = i + 1,
                None => {
                    out.insert(at, m);
                    at += 1;
                }
            }
        }
        out
    }

    /// The modules that are on and on `side`, in order, without the ones
    /// drawn in another module's segment right behind it (git status after
    /// the branch): what the ordering list shows and moves.
    pub fn arrange_rows(&self, side: Side) -> Vec<&'static Module> {
        self.ordered()
            .into_iter()
            .filter(|m| self.module_on(m) && self.module_side(m) == side)
            .filter(|m| m.lead() == m.id || module(m.lead()).is_none_or(|lead| !self.module_on(lead) || self.module_side(lead) != side))
            .collect()
    }

    /// The modules drawn in `row`'s segment behind it, which move with it.
    pub fn followers(&self, row: &Module) -> Vec<&'static Module> {
        let side = self.module_side(row);
        self.ordered()
            .into_iter()
            .filter(|m| m.id != row.id && m.lead() == row.id && self.module_on(m) && self.module_side(m) == side)
            .collect()
    }

    /// Move module `id` (with its followers) before the previous or after
    /// the next row on its side. Returns whether it moved. The order goes
    /// back to empty when it matches Starship's.
    pub fn move_module(&mut self, id: &str, up: bool) -> bool {
        let Some(m) = module(id) else { return false };
        let rows = self.arrange_rows(self.module_side(m));
        let Some(i) = rows.iter().position(|r| r.id == id) else { return false };
        let Some(j) = (if up { i.checked_sub(1) } else { Some(i + 1) }).filter(|&j| j < rows.len()) else { return false };
        let block = |r: &'static Module| -> Vec<&'static Module> { std::iter::once(r).chain(self.followers(r)).collect() };
        let (moving, target) = (block(rows[i]), block(rows[j]));
        let mut order: Vec<&'static Module> = self.ordered().into_iter().filter(|m| self.module_on(m)).collect();
        order.retain(|m| !moving.contains(m));
        let anchor = if up { target[0] } else { *target.last().expect("a block has its row") };
        let Some(at) = order.iter().position(|m| *m == anchor) else { return false };
        let at = if up { at } else { at + 1 };
        order.splice(at..at, moving);
        let starship: Vec<&'static Module> = MODULES.iter().filter(|m| self.module_on(m)).collect();
        self.order = if order == starship { Vec::new() } else { order.iter().map(|m| m.id.to_owned()).collect() };
        true
    }

    /// Put module `m` on `side`, keeping no entry when that's its default.
    pub fn set_module_side(&mut self, m: &Module, side: Side) {
        let default = default_side(m);
        self.edit_module(m.id, |c| c.side = (side != default).then_some(side));
    }
}
