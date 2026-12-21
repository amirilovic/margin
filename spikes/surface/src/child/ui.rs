//! The demo UI the child draws: a button with a counter, two text fields and a long list.

/// State of the demo panel.
pub struct Demo {
    pub count: u64,
    pub single: String,
    pub multi: String,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            count: 0,
            single: String::new(),
            multi: "Several lines.\nType here too.".into(),
        }
    }
}

impl Demo {
    /// One line describing the state, for the log.
    pub fn summary(&self) -> String {
        format!(
            "count={} single={:?} multi={:?}",
            self.count, self.single, self.multi
        )
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Surface spike");
            ui.label("Drawn by surface-child into an IOSurface, shown by GPUI.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Count").clicked() {
                    self.count += 1;
                }
                ui.label(format!("Clicked {} times", self.count));
            });
            ui.add_space(8.0);
            ui.label("Single line");
            ui.add(
                egui::TextEdit::singleline(&mut self.single)
                    .hint_text("Type, try Option+e then e, or a Japanese IME")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(8.0);
            ui.label("Multiple lines");
            ui.add(
                egui::TextEdit::multiline(&mut self.multi)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(8.0);
            ui.label("Long list");
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for row in 1..=1000 {
                        ui.label(format!("Row {row}"));
                    }
                });
        });
    }
}
