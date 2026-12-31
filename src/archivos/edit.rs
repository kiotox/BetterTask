//! Una línea de texto que se escribe: la búsqueda, la dirección y el nombre de un archivo.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Default, Clone)]
pub struct Edit {
    chars: Vec<char>,
    pub caret: usize,
    /// El otro extremo de lo seleccionado.
    pub anchor: usize,
}

impl Edit {
    /// Con ese texto ya escrito y seleccionados sus `chosen` primeros caracteres.
    pub fn with(text: &str, chosen: usize) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let caret = chosen.min(chars.len());
        Self { chars, caret, anchor: 0 }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn before(&self, at: usize) -> String {
        self.chars[..at.min(self.chars.len())].iter().collect()
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn range(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn chosen(&self) -> String {
        let (a, b) = self.range();
        self.chars[a..b].iter().collect()
    }

    pub fn insert(&mut self, text: &str) {
        let (a, b) = self.range();
        let new: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
        self.caret = a + new.len();
        self.anchor = self.caret;
        self.chars.splice(a..b, new);
    }

    pub fn put(&mut self, at: usize, extend: bool) {
        self.caret = at.min(self.chars.len());
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn all(&mut self) {
        (self.anchor, self.caret) = (0, self.chars.len());
    }

    /// Una tecla de edición. Devuelve si la ha usado.
    pub fn key(&mut self, vk: VIRTUAL_KEY, shift: bool, ctrl: bool) -> bool {
        let (a, b) = self.range();
        match vk {
            VK_LEFT if a != b && !shift => self.put(a, false),
            VK_RIGHT if a != b && !shift => self.put(b, false),
            VK_LEFT => self.put(self.step(false, ctrl), shift),
            VK_RIGHT => self.put(self.step(true, ctrl), shift),
            VK_HOME => self.put(0, shift),
            VK_END => self.put(self.chars.len(), shift),
            VK_BACK | VK_DELETE => {
                if a == b {
                    self.anchor = self.step(vk == VK_DELETE, ctrl);
                }
                self.insert("");
            }
            VK_A if ctrl => self.all(),
            _ => return false,
        }
        true
    }

    fn step(&self, ahead: bool, word: bool) -> usize {
        let mut at = self.caret;
        loop {
            let next = if ahead { at + 1 } else { at.wrapping_sub(1) };
            if next > self.chars.len() {
                return at;
            }
            at = next;
            // Una palabra acaba donde empieza la siguiente
            let edge = at == 0 || at == self.chars.len() || (self.chars[at].is_alphanumeric() && !self.chars[at - 1].is_alphanumeric());
            if !word || edge {
                return at;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_what_is_selected() {
        let mut e = Edit::with("foto.jpg", 4);
        e.insert("ñu\n");
        assert_eq!((e.text().as_str(), e.caret), ("ñu.jpg", 2));
        e.key(VK_BACK, false, false);
        e.key(VK_BACK, false, false);
        e.key(VK_BACK, false, false);
        e.key(VK_DELETE, false, false);
        assert_eq!(e.text(), "jpg");
    }

    #[test]
    fn the_caret_moves_by_words_and_never_leaves() {
        let mut e = Edit::with("uno dos", 0);
        e.key(VK_LEFT, false, false);
        e.key(VK_RIGHT, false, true);
        assert_eq!(e.caret, 4);
        e.key(VK_RIGHT, true, true);
        assert_eq!(e.chosen(), "dos");
        e.key(VK_BACK, false, true);
        e.key(VK_BACK, false, true);
        e.key(VK_BACK, false, true);
        assert!(e.is_empty());
    }
}
