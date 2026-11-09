use zgui::prelude::*;

fn main() -> Result<(), zgui::Error> {
    app()
        .with_title("oilfm")
        .with_size(480.0, 320.0)
        .with_stylesheet(":root { background: white; } .hello { color: black; font-size: 24px; }")
        .run(|| view! { text(class = "hello") {"oilfm"} })
}
