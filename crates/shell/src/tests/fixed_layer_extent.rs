//! BUG-1875: rect-ы viewport-fixed overlay (`BeginFixedLayer`…`EndFixedLayer`) не
//! растягивают paint-экстент страницы — зеркало layout-walk scrollable overflow.

use super::*;

#[test]
fn fixed_layer_rects_do_not_extend_paint_extent() {
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let c = Color { r: 255, g: 0, b: 0, a: 255 };
    let fill = |x, y, w, h| DisplayCommand::FillRect { rect: Rect::new(x, y, w, h), color: c };
    let dl = vec![
        fill(0.0, 0.0, 800.0, 600.0),
        DisplayCommand::BeginFixedLayer,
        fill(5000.0, 0.0, 200.0, 50.0),
        // клип внутри fixed-слоя не должен ни ограничить последующие rect-ы,
        // ни оставить несбалансированный стек
        DisplayCommand::PushClipRect { rect: Rect::new(0.0, 0.0, 100.0, 100.0) },
        fill(0.0, 5000.0, 50.0, 200.0),
        DisplayCommand::PopClip,
        // вложенный fixed-слой (fixed внутри fixed — оба CB=вьюпорт)
        DisplayCommand::BeginFixedLayer,
        fill(9000.0, 9000.0, 100.0, 100.0),
        DisplayCommand::EndFixedLayer,
        DisplayCommand::EndFixedLayer,
        fill(0.0, 0.0, 300.0, 900.0),
    ];
    assert_eq!(content_width_of(&dl), 800.0, "fixed overlay не растягивает ширину");
    assert_eq!(content_height_of(&dl), 900.0, "fixed overlay не растягивает высоту");
}

#[test]
fn page_rects_outside_fixed_layer_still_extend_paint_extent() {
    use lumen_layout::Color;
    use lumen_paint::DisplayCommand;
    let c = Color { r: 0, g: 0, b: 255, a: 255 };
    let dl = vec![
        DisplayCommand::BeginFixedLayer,
        DisplayCommand::FillRect { rect: Rect::new(0.0, 0.0, 100.0, 100.0), color: c },
        DisplayCommand::EndFixedLayer,
        DisplayCommand::FillRect { rect: Rect::new(0.0, 0.0, 3000.0, 5000.0), color: c },
    ];
    assert_eq!(content_width_of(&dl), 3000.0);
    assert_eq!(content_height_of(&dl), 5000.0);
}
