//! Property trees (Chromium-style) — структура, на которую compositor
//! фиксирует mutable properties layout-дерева для off-main-thread reuse.
//!
//! Sprint 0 — контракты: 4 параллельных дерева (Transform / Scroll / Effect /
//! Clip), вектор узлов + parent-индексы. Реальное построение из style + layout —
//! в P1 п.2B; commit в compositor — P2 п.1B.
//!
//! Идея: вместо того чтобы compositor шёл по layout-дереву и заново
//! комбинировал свойства, layout публикует **4 отдельных дерева**, каждое
//! отвечает за свой "канал":
//!
//! - **TransformTree** — accumulated transform matrix вдоль chain of ancestors;
//!   compositor применяет ровно одну матрицу на каждый layer.
//! - **ScrollTree** — scrollable areas + their offsets; compositor может
//!   двигать subtree без main-thread thread.
//! - **EffectTree** — opacity / blur / filter / blend-mode / isolation.
//! - **ClipTree** — clip rect-ы для overflow / clip-path / `<iframe>`.
//!
//! Между деревьями нет shared topology — у каждого свой parent-граф,
//! который не обязан совпадать с layout-родителями. На этапе Phase 0 мы
//! строим parent-граф каждого дерева отдельно: parent узла — *ближайший
//! ancestor*, который сам внёс узел в это дерево (если такого нет — root).
//! Это совпадает с тем, что Blink называет «property tree fragmentation»
//! на простом сайте: position:fixed-узел всё ещё связан с предком в
//! TransformTree (через identity-цепочку), но в ScrollTree фактически
//! сидит под root, потому что ни один ancestor не сделал scroll node.
//!
//! Phase 0: ни одно из этих деревьев пока не подгружается в compositor —
//! commit реализует P2 в п.1B (compositor-scaffolding).

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use lumen_core::geom::{Rect, Size};
use serde::{Deserialize, Serialize};

use crate::box_tree::{BoxKind, LayoutBox};
use crate::motion_path::resolve_motion_transform;
use crate::style::{ComputedStyle, FilterFn, Isolation, Length, MixBlendMode, Overflow, TransformFn};

/// Идентификатор узла в любом из четырёх деревьев. Уникален в пределах своего
/// дерева (в TransformTree свой набор id, в ScrollTree свой, и т.д.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PropertyTreeNodeId(pub u32);

impl PropertyTreeNodeId {
    /// Корневой узел любого дерева (identity-преобразование).
    pub const ROOT: Self = Self(0);

    pub fn raw(self) -> u32 {
        self.0
    }
}

/// 4×4 матрица в column-major порядке (как принято в OpenGL / WebGPU).
/// Для Sprint 0 хранится как 16 `f32`-х; на этапе compositor offload P2
/// положит её в GPU buffer напрямую.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
    /// Identity-матрица.
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]);

    pub fn is_identity(&self) -> bool {
        self.0 == Self::IDENTITY.0
    }

    /// 2D translation. Z и W колонки остаются identity.
    pub fn translation_2d(tx: f32, ty: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[12] = tx;
        m.0[13] = ty;
        m
    }

    /// 2D scale. CSS Transforms L1 §13.4.
    pub fn scale_2d(sx: f32, sy: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[0] = sx;
        m.0[5] = sy;
        m
    }

    /// 2D rotation вокруг Z (положительный угол — против часовой стрелки в
    /// математической системе координат, что соответствует CSS-кoнвенции
    /// «по часовой» при Y-вниз). `theta` в радианах.
    pub fn rotate_2d(theta: f32) -> Self {
        let c = theta.cos();
        let s = theta.sin();
        Self([
            c, s, 0.0, 0.0, //
            -s, c, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    /// `skewX(angle)` — сдвигает X пропорционально Y. CSS Transforms L1 §13.7.
    pub fn skew_x(angle: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[4] = angle.tan();
        m
    }

    /// `skewY(angle)` — сдвигает Y пропорционально X.
    pub fn skew_y(angle: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[1] = angle.tan();
        m
    }

    /// 2D affine `matrix(a, b, c, d, e, f)` (CSS Transforms L1 §13.10) →
    /// 4×4 column-major. Семантика: x' = a·x + c·y + e, y' = b·x + d·y + f.
    pub fn from_2d_affine(a: f32, b: f32, c: f32, d: f32, e: f32, f: f32) -> Self {
        Self([
            a, b, 0.0, 0.0, //
            c, d, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            e, f, 0.0, 1.0,
        ])
    }

    /// Композиция матриц: `lhs * rhs`. Для column-major OpenGL-конвенции
    /// `(lhs * rhs)[col, row] = Σ_k lhs[k, row] · rhs[col, k]`. Применение
    /// результата к точке: `M·p` сначала применяет rhs, затем lhs — это
    /// нужно для CSS-цепочки `transform: A B C` (= A после B после C).
    pub fn multiply(&self, rhs: &Self) -> Self {
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                let mut acc = 0.0;
                for k in 0..4 {
                    // lhs[k, row] = lhs.0[k * 4 + row]
                    // rhs[col, k] = rhs.0[col * 4 + k]
                    acc += self.0[k * 4 + row] * rhs.0[col * 4 + k];
                }
                out[col * 4 + row] = acc;
            }
        }
        Self(out)
    }

    /// Инверсия 2D affine-матрицы. Возвращает `None`, если матрица
    /// сингулярна (`det == 0`). Используется hit testing-ом для
    /// преобразования viewport-точки в локальные координаты бокса
    /// (forward transform применяется к точкам бокса при рисовании →
    /// обратный — при hit-тесте).
    ///
    /// Phase 0 ограничение: предполагает, что Z/W колонки — identity
    /// (что верно для всех текущих `TransformFn`: translate / rotate /
    /// scale / skew / matrix2d). Полный 4×4 invert понадобится только
    /// при появлении 3D-трансформов.
    pub fn invert_2d_affine(&self) -> Option<Self> {
        let a = self.0[0];
        let b = self.0[1];
        let c = self.0[4];
        let d = self.0[5];
        let e = self.0[12];
        let f = self.0[13];
        let det = a * d - b * c;
        if det.abs() < f32::EPSILON {
            return None;
        }
        let inv_det = 1.0 / det;
        Some(Self::from_2d_affine(
            d * inv_det,
            -b * inv_det,
            -c * inv_det,
            a * inv_det,
            (c * f - d * e) * inv_det,
            (b * e - a * f) * inv_det,
        ))
    }

    /// Применяет 2D affine часть матрицы к точке `(x, y)`. Z/W колонки
    /// игнорируются: считаются identity (см. `invert_2d_affine`).
    /// Возвращает `(x', y')` в той же системе координат, что и входная
    /// точка после применения этой матрицы.
    pub fn transform_point_2d(&self, x: f32, y: f32) -> (f32, f32) {
        let a = self.0[0];
        let b = self.0[1];
        let c = self.0[4];
        let d = self.0[5];
        let e = self.0[12];
        let f = self.0[13];
        (a * x + c * y + e, b * x + d * y + f)
    }

    // ── CSS Transforms L2 §3 — 3D-конструкторы ─────────────────────────────
    // Все матрицы — column-major (`m.0[col*4 + row]`), точка применяется как
    // `p' = M·p` (см. `multiply` / `transform_point_2d`). Конвенция совпадает
    // со spec'ом css-transforms-2, где матрица умножает столбец `[x y z 1]ᵀ`.

    /// CSS `perspective(<length>)` — матрица перспективной проекции с фокусным
    /// расстоянием `d` (CSS-px от плоскости z=0 до камеры). Identity, кроме
    /// `M[3][2] = -1/d` (column-major индекс 11), что даёт `w' = 1 − z/d`:
    /// точка с положительным z (ближе к зрителю) получает `w' < 1` → после
    /// деления увеличивается; отрицательный z → уменьшается.
    ///
    /// Caller обязан передавать `d > 0` (CSS приводит `perspective: 0` к
    /// `none`, см. `ComputedStyle::perspective`).
    #[must_use]
    pub fn perspective(d: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[11] = -1.0 / d;
        m
    }

    /// 3D translation. CSS `translate3d(tx, ty, tz)` / `translateZ(tz)`.
    #[must_use]
    pub fn translate_3d(tx: f32, ty: f32, tz: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[12] = tx;
        m.0[13] = ty;
        m.0[14] = tz;
        m
    }

    /// 3D scale. CSS `scale3d(sx, sy, sz)` / `scaleZ(sz)`.
    #[must_use]
    pub fn scale_3d(sx: f32, sy: f32, sz: f32) -> Self {
        let mut m = Self::IDENTITY;
        m.0[0] = sx;
        m.0[5] = sy;
        m.0[10] = sz;
        m
    }

    /// Поворот вокруг оси X. CSS `rotateX(theta)`, `theta` в радианах.
    /// Spec-матрица: `y' = cos·y − sin·z`, `z' = sin·y + cos·z`.
    #[must_use]
    pub fn rotate_x(theta: f32) -> Self {
        let c = theta.cos();
        let s = theta.sin();
        let mut m = Self::IDENTITY;
        m.0[5] = c; // M[1][1]
        m.0[6] = s; // M[2][1]
        m.0[9] = -s; // M[1][2]
        m.0[10] = c; // M[2][2]
        m
    }

    /// Поворот вокруг оси Y. CSS `rotateY(theta)`, `theta` в радианах.
    /// Spec-матрица: `x' = cos·x + sin·z`, `z' = −sin·x + cos·z`.
    #[must_use]
    pub fn rotate_y(theta: f32) -> Self {
        let c = theta.cos();
        let s = theta.sin();
        let mut m = Self::IDENTITY;
        m.0[0] = c; // M[0][0]
        m.0[2] = -s; // M[2][0]
        m.0[8] = s; // M[0][2]
        m.0[10] = c; // M[2][2]
        m
    }

    /// Поворот вокруг оси Z. CSS `rotateZ(theta)` ≡ `rotate(theta)`.
    /// Делегирует в `rotate_2d` (та же CSS-конвенция «по часовой» при Y-вниз).
    #[must_use]
    pub fn rotate_z(theta: f32) -> Self {
        Self::rotate_2d(theta)
    }

    /// CSS `rotate3d(x, y, z, theta)` — поворот вокруг произвольной оси.
    /// Ось нормализуется; нулевой вектор (`x=y=z=0`) трактуется как identity
    /// (spec: невалидно, но безопасный no-op). Формула из css-transforms-2
    /// §3.2 на полуугловых синусах (`sq = sin²(θ/2)`, `sc = sin(θ/2)cos(θ/2)`).
    #[must_use]
    pub fn rotate_3d(x: f32, y: f32, z: f32, theta: f32) -> Self {
        let len = (x * x + y * y + z * z).sqrt();
        if len < f32::EPSILON {
            return Self::IDENTITY;
        }
        let (x, y, z) = (x / len, y / len, z / len);
        let half = theta * 0.5;
        let sin_h = half.sin();
        let sq = sin_h * sin_h;
        let sc = sin_h * half.cos();

        // M[row][col] из spec; ниже сразу в column-major (m.0[col*4 + row]).
        let m00 = 1.0 - 2.0 * (y * y + z * z) * sq;
        let m01 = 2.0 * (x * y * sq - z * sc);
        let m02 = 2.0 * (x * z * sq + y * sc);
        let m10 = 2.0 * (x * y * sq + z * sc);
        let m11 = 1.0 - 2.0 * (x * x + z * z) * sq;
        let m12 = 2.0 * (y * z * sq - x * sc);
        let m20 = 2.0 * (x * z * sq - y * sc);
        let m21 = 2.0 * (y * z * sq + x * sc);
        let m22 = 1.0 - 2.0 * (x * x + y * y) * sq;
        Self([
            m00, m10, m20, 0.0, //
            m01, m11, m21, 0.0, //
            m02, m12, m22, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    /// CSS `matrix3d(m11, …, m44)` — 16 значений в column-major порядке
    /// (как в CSS-спеке: `m11..m14` — первый столбец). Хранится напрямую.
    #[must_use]
    pub fn from_3d(values: [f32; 16]) -> Self {
        Self(values)
    }

    /// Применяет полную 4×4 матрицу к точке `(x, y, z)` и выполняет
    /// перспективное деление на `w'`. Возвращает экранные `(x', y')` —
    /// проекцию на плоскость z=0 (depth отбрасывается: depth buffer не
    /// реализован, см. [`is_2d_affine`]). При `w' ≈ 0` (точка на плоскости
    /// камеры) деление пропускается, чтобы не возвращать ±inf.
    #[must_use]
    pub fn project_point(&self, x: f32, y: f32, z: f32) -> (f32, f32) {
        let m = &self.0;
        let xp = m[0] * x + m[4] * y + m[8] * z + m[12];
        let yp = m[1] * x + m[5] * y + m[9] * z + m[13];
        let wp = m[3] * x + m[7] * y + m[11] * z + m[15];
        if wp.abs() < f32::EPSILON {
            (xp, yp)
        } else {
            (xp / wp, yp / wp)
        }
    }

    /// Как [`project_point`](Self::project_point), но возвращает и
    /// перспективно-делённую глубину `z'`. Используется depth-sort
    /// компоновщиком (CSS Transforms L2 §6.2): экранные `(x', y')` нужны
    /// для отрисовки, `z'` — для упорядочивания пересекающихся плоскостей.
    /// При `w' ≈ 0` деление пропускается (см. [`project_point`]).
    #[must_use]
    pub fn project_point_z(&self, x: f32, y: f32, z: f32) -> (f32, f32, f32) {
        let m = &self.0;
        let xp = m[0] * x + m[4] * y + m[8] * z + m[12];
        let yp = m[1] * x + m[5] * y + m[9] * z + m[13];
        let zp = m[2] * x + m[6] * y + m[10] * z + m[14];
        let wp = m[3] * x + m[7] * y + m[11] * z + m[15];
        if wp.abs() < f32::EPSILON {
            (xp, yp, zp)
        } else {
            (xp / wp, yp / wp, zp / wp)
        }
    }

    /// Возвращает только трансформированную z-координату точки `(x, y, z)`
    /// **без** перспективного деления — это z в системе координат 3D
    /// rendering context (CSS Transforms L2 §6.1). Depth-sort использует
    /// именно эту величину (не `project_point_z`): сортировка плоскостей
    /// происходит в пространстве 3D-контекста до перспективной проекции,
    /// иначе деление на `w'` исказило бы порядок при больших |z|.
    /// Положительный z = ближе к зрителю (CSS-конвенция).
    #[must_use]
    pub fn transform_z(&self, x: f32, y: f32, z: f32) -> f32 {
        let m = &self.0;
        m[2] * x + m[6] * y + m[10] * z + m[14]
    }

    /// `true`, если матрица — чистое 2D affine-преобразование (Z/W-строки
    /// и столбцы в identity-значениях). Renderer использует это как
    /// быстрый путь: 2D affine применяется без перспективного деления, что
    /// сохраняет побитовую идентичность со старым 2D-конвейером.
    #[must_use]
    pub fn is_2d_affine(&self) -> bool {
        let m = &self.0;
        m[2] == 0.0
            && m[3] == 0.0
            && m[6] == 0.0
            && m[7] == 0.0
            && m[8] == 0.0
            && m[9] == 0.0
            && m[10] == 1.0
            && m[11] == 0.0
            && m[14] == 0.0
            && m[15] == 1.0
    }
}

impl Default for Mat4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// Узел TransformTree. Хранит локальный transform; accumulated transform
/// вычисляется compositor-ом обходом до root.
#[derive(Debug, Clone, Default)]
pub struct TransformNode {
    pub id: PropertyTreeNodeId,
    /// `None` для root; иначе индекс родителя в `TransformTree::nodes`.
    pub parent: Option<PropertyTreeNodeId>,
    /// Локальная матрица (только этот узел, без accumulation).
    pub local: Mat4,
}

/// Дерево transform-преобразований. Корень — identity.
#[derive(Debug, Clone, Default)]
pub struct TransformTree {
    pub nodes: Vec<TransformNode>,
}

impl TransformTree {
    /// Sprint 0 stub: только root с identity.
    pub fn empty() -> Self {
        Self {
            nodes: vec![TransformNode {
                id: PropertyTreeNodeId::ROOT,
                parent: None,
                local: Mat4::IDENTITY,
            }],
        }
    }

    pub fn root(&self) -> &TransformNode {
        &self.nodes[0]
    }
}

/// Узел ScrollTree. Хранит scrollable rect и текущий scroll offset.
#[derive(Debug, Clone, Default)]
pub struct ScrollNode {
    pub id: PropertyTreeNodeId,
    pub parent: Option<PropertyTreeNodeId>,
    /// Размер contents — может быть больше container_size, что делает
    /// его scrollable.
    pub scroll_container: Rect,
    /// Текущее смещение содержимого в пикселях (x — горизонталь, y — вертикаль).
    /// Положительное y = прокручено вниз (стандартная CSS-семантика).
    pub offset_x: f32,
    pub offset_y: f32,
}

#[derive(Debug, Clone, Default)]
pub struct ScrollTree {
    pub nodes: Vec<ScrollNode>,
}

impl ScrollTree {
    pub fn empty() -> Self {
        Self {
            nodes: vec![ScrollNode {
                id: PropertyTreeNodeId::ROOT,
                parent: None,
                scroll_container: Rect::ZERO,
                offset_x: 0.0,
                offset_y: 0.0,
            }],
        }
    }

    pub fn root(&self) -> &ScrollNode {
        &self.nodes[0]
    }
}

/// Узел EffectTree. Хранит opacity / filter / blend-mode — всё, что
/// требует отдельного off-screen pass или дополнительной alpha-операции.
#[derive(Debug, Clone)]
pub struct EffectNode {
    pub id: PropertyTreeNodeId,
    pub parent: Option<PropertyTreeNodeId>,
    /// 0.0..=1.0 (1.0 — полностью непрозрачно).
    pub opacity: f32,
    /// CSS Filter Effects L1. Sprint 0: bool «есть ли filter». Реальный
    /// список — в P1 п.2B (вынесем сюда `Vec<FilterFn>` или построим bridge
    /// с `ComputedStyle::filter`).
    pub has_filter: bool,
    /// CSS Compositing L1 — isolation. `true` если контекст изолирован
    /// (новая backdrop-группа).
    pub isolate: bool,
}

impl Default for EffectNode {
    fn default() -> Self {
        Self {
            id: PropertyTreeNodeId::ROOT,
            parent: None,
            opacity: 1.0,
            has_filter: false,
            isolate: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EffectTree {
    pub nodes: Vec<EffectNode>,
}

impl EffectTree {
    pub fn empty() -> Self {
        Self {
            nodes: vec![EffectNode::default()],
        }
    }

    pub fn root(&self) -> &EffectNode {
        &self.nodes[0]
    }
}

/// Узел ClipTree. Хранит clip rectangle в локальных координатах (т.е.
/// родительского scroll / transform space).
#[derive(Debug, Clone, Default)]
pub struct ClipNode {
    pub id: PropertyTreeNodeId,
    pub parent: Option<PropertyTreeNodeId>,
    /// `None` = no clip (бесконечная область). `Some(rect)` = ограничить
    /// видимую область прямоугольником.
    pub clip: Option<Rect>,
}

#[derive(Debug, Clone, Default)]
pub struct ClipTree {
    pub nodes: Vec<ClipNode>,
}

impl ClipTree {
    pub fn empty() -> Self {
        Self {
            nodes: vec![ClipNode {
                id: PropertyTreeNodeId::ROOT,
                parent: None,
                clip: None,
            }],
        }
    }

    pub fn root(&self) -> &ClipNode {
        &self.nodes[0]
    }
}

/// 4-deep property trees — единая поверхность, которую layout
/// commits в compositor (P2 п.1B).
///
/// Sprint 0 stub: все 4 — `*::empty()` с одним root-узлом.
#[derive(Debug, Clone, Default)]
pub struct PropertyTrees {
    pub transform: TransformTree,
    pub scroll: ScrollTree,
    pub effect: EffectTree,
    pub clip: ClipTree,
}

impl PropertyTrees {
    /// Sprint 0 stub: все 4 дерева — empty roots.
    pub fn empty() -> Self {
        Self {
            transform: TransformTree::empty(),
            scroll: ScrollTree::empty(),
            effect: EffectTree::empty(),
            clip: ClipTree::empty(),
        }
    }

    /// Совместимость с Sprint 0: пустые root-only деревья. Используется
    /// тестами compositor-stub-а у P2 до перехода на реальный `build`.
    pub fn build_stub() -> Self {
        Self::empty()
    }

    /// Построение property trees из layout-дерева (P1 п.2B).
    ///
    /// Алгоритм: pre-order обход `LayoutBox`, для каждого box-а четыре
    /// независимые проверки (по одной на дерево). Если style триггерит
    /// узел — добавляем его, и его id становится текущим parent для
    /// потомков в этом конкретном дереве. Иначе потомки используют тот
    /// же parent, что и сам box.
    ///
    /// Триггеры (одинаковые между Phase 0 и Phase 1; уточняются в Phase 2+):
    /// - **TransformNode** — `style.transform` непустой;
    /// - **ScrollNode** — overflow-x или overflow-y создаёт scroll
    ///   container, т.е. != `Visible` (CSS Overflow L3 §3.2);
    /// - **EffectNode** — `opacity < 1`, или `filter` непустой, или
    ///   `mix-blend-mode != normal`, или `isolation: isolate`;
    /// - **ClipNode** — `clip-path != none`, или overflow-x/y
    ///   ограничивает рисунок (`Hidden`/`Clip`/`Scroll`/`Auto`).
    ///
    /// Анонимные / inline-run boxes пропускаются: их стиль клонирован от
    /// родителя, и каждый InlineRun под `opacity:0.5` иначе порождал бы
    /// фантомный effect-узел. Проверка совпадает с
    /// `box_can_own_stacking_context` в [`crate::stacking`] — обе подсистемы
    /// договорились, что только Block / Image боксы «несут» property tree
    /// узлы.
    pub fn build(root: &LayoutBox) -> Self {
        let mut trees = Self::empty();
        for child in &root.children {
            walk(
                child,
                PropertyTreeNodeId::ROOT,
                PropertyTreeNodeId::ROOT,
                PropertyTreeNodeId::ROOT,
                PropertyTreeNodeId::ROOT,
                &mut trees,
            );
        }
        #[cfg(debug_assertions)]
        trees.clip.assert_every_node_reachable_from_root();
        trees
    }
}

impl ClipTree {
    /// DEVX-8a: every `ClipNode` must be reachable from the root by following
    /// `parent` links. `walk` assigns each node's id as `nodes.len()` *before*
    /// pushing it and only ever passes an already-pushed node's id down as the
    /// next `clip_parent`, so `parent.raw() < id.raw()` holds for every
    /// non-root node by construction — a violation means a future edit to
    /// `walk` started handing out a parent id that doesn't exist yet (a
    /// dangling reference) or reused an id (a cycle).
    #[cfg(debug_assertions)]
    fn assert_every_node_reachable_from_root(&self) {
        for node in &self.nodes {
            if node.id == PropertyTreeNodeId::ROOT {
                debug_assert!(node.parent.is_none(), "DEVX-8a: ClipTree root must have no parent");
                continue;
            }
            let parent = node.parent;
            debug_assert!(
                parent.is_some_and(|p| p.raw() < node.id.raw()),
                "DEVX-8a: ClipNode {:?} not reachable from root (parent={:?})",
                node.id,
                parent
            );
        }
    }
}

/// Те же правила, что в `stacking::box_can_own_stacking_context`: только
/// «настоящие» layout-боксы (Block / replaced-элементы), привязанные к
/// DOM-элементу, могут владеть property-tree-узлами. Анонимные InlineRun-ы
/// пропускаются.
fn box_can_own_property_node(b: &LayoutBox) -> bool {
    matches!(
        b.kind,
        BoxKind::Block | BoxKind::Table | BoxKind::Image { .. } | BoxKind::Canvas { .. } | BoxKind::Video { .. } | BoxKind::Iframe { .. } | BoxKind::Audio { .. } | BoxKind::FormControl { .. }
    )
}

/// Reference box для процентов и относительных длин в `translate*()` /
/// свойстве `translate`: размер border box элемента и `font-size` (CSS
/// Transforms L1 §3, «percentages refer to the size of the reference box»).
/// `Default` (нули) = «бокса нет»: процент даёт 0, как раньше.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TransformRef {
    /// Ширина border box, px.
    pub width: f32,
    /// Высота border box, px.
    pub height: f32,
    /// `font-size` элемента — база для `em` внутри `calc()`.
    pub em: f32,
}

impl TransformRef {
    /// Reference box бокса по `transform-box` (см. [`transform_reference_rect`]):
    /// border box для `view-box` (initial) / `border-box` / `stroke-box`,
    /// content box для `content-box` / `fill-box`.
    #[must_use]
    pub fn of_box(b: &LayoutBox) -> Self {
        let r = transform_reference_rect(b);
        Self { width: r.width, height: r.height, em: b.style.font_size }
    }
}

/// Reference box трансформации в тех же координатах, что и `b.rect`
/// (CSS Transforms L1 §transform-box). Для элемента с CSS layout box
/// `content-box`/`fill-box` = content box, `border-box`/`stroke-box`/`view-box`
/// = border box (`b.rect`).
#[must_use]
pub fn transform_reference_rect(b: &LayoutBox) -> Rect {
    use crate::style::TransformBox;
    match b.style.transform_box {
        TransformBox::ContentBox | TransformBox::FillBox => {
            let s = &b.style;
            let em = s.font_size;
            let bw = b.rect.width;
            let vp = Size::default();
            let [pt, pr, pb, pl] = b.used_padding.unwrap_or_else(|| {
                [
                    s.padding_top.resolve_or_zero(em, bw, vp),
                    s.padding_right.resolve_or_zero(em, bw, vp),
                    s.padding_bottom.resolve_or_zero(em, bw, vp),
                    s.padding_left.resolve_or_zero(em, bw, vp),
                ]
            });
            Rect::new(
                b.rect.x + s.border_left_width + pl,
                b.rect.y + s.border_top_width + pt,
                (b.rect.width - s.border_left_width - s.border_right_width - pl - pr).max(0.0),
                (b.rect.height - s.border_top_width - s.border_bottom_width - pt - pb).max(0.0),
            )
        }
        TransformBox::BorderBox | TransformBox::StrokeBox | TransformBox::ViewBox => b.rect,
    }
}

/// `transform-origin` в локальных px бокса (от левого верхнего угла `b.rect`):
/// смещение reference box + проценты/px от его размера.
#[must_use]
pub fn transform_origin_local(b: &LayoutBox) -> (f32, f32) {
    let r = transform_reference_rect(b);
    let (ox, oy, _) = b.style.transform_origin;
    (r.x - b.rect.x + ox.resolve(r.width), r.y - b.rect.y + oy.resolve(r.height))
}

/// `transform-origin` в viewport-координатах (там же, где `b.rect`).
#[must_use]
pub fn transform_origin_pivot(b: &LayoutBox) -> (f32, f32) {
    let (lx, ly) = transform_origin_local(b);
    (b.rect.x + lx, b.rect.y + ly)
}

/// Матрица `translate(x, y)` / `translate3d(x, y, z)` с `<length-percentage>`
/// по X (против ширины) и Y (против высоты). Нерезолвимое значение — 0.
#[must_use]
pub fn translate_lp_matrix(x: &Length, y: &Length, z: f32, r: TransformRef) -> Mat4 {
    let tx = x.resolve(r.em, Some(r.width), Size::default()).unwrap_or(0.0);
    let ty = y.resolve(r.em, Some(r.height), Size::default()).unwrap_or(0.0);
    if z == 0.0 { Mat4::translation_2d(tx, ty) } else { Mat4::translate_3d(tx, ty, z) }
}

/// Вычислить локальную transform-матрицу элемента. CSS Transforms L1 §13:
/// итог = T(origin) · M · T(-origin), где `M` — произведение функций
/// `transform` слева направо. `origin` — локальные координаты pivot-а в
/// CSS px относительно начала бокса.
///
/// Используется property tree builder-ом (`walk`), а также paint-стороной
/// для эмиссии `DisplayCommand::PushTransform` и hit-тестом (косвенно через
/// `forward_box_transform`).
pub fn compute_local_transform(fns: &[TransformFn], origin: (f32, f32, f32), r: TransformRef) -> Mat4 {
    let mut m = Mat4::IDENTITY;
    for f in fns {
        let step = match *f {
            TransformFn::Translate(x, y) => Mat4::translation_2d(x, y),
            TransformFn::TranslateX(x) => Mat4::translation_2d(x, 0.0),
            TransformFn::TranslateY(y) => Mat4::translation_2d(0.0, y),
            TransformFn::TranslateZ(tz) => Mat4::translate_3d(0.0, 0.0, tz),
            TransformFn::Translate3d(tx, ty, tz) => Mat4::translate_3d(tx, ty, tz),
            TransformFn::TranslateLp(ref x, ref y, tz) => translate_lp_matrix(x, y, tz, r),
            TransformFn::Rotate(theta) => Mat4::rotate_2d(theta),
            TransformFn::RotateX(theta) => Mat4::rotate_x(theta),
            TransformFn::RotateY(theta) => Mat4::rotate_y(theta),
            TransformFn::RotateZ(theta) => Mat4::rotate_z(theta),
            TransformFn::Rotate3d(x, y, z, theta) => Mat4::rotate_3d(x, y, z, theta),
            TransformFn::Scale(sx, sy) => Mat4::scale_2d(sx, sy),
            TransformFn::ScaleX(sx) => Mat4::scale_2d(sx, 1.0),
            TransformFn::ScaleY(sy) => Mat4::scale_2d(1.0, sy),
            TransformFn::ScaleZ(sz) => Mat4::scale_3d(1.0, 1.0, sz),
            TransformFn::Scale3d(sx, sy, sz) => Mat4::scale_3d(sx, sy, sz),
            TransformFn::SkewX(a) => Mat4::skew_x(a),
            TransformFn::SkewY(a) => Mat4::skew_y(a),
            TransformFn::Matrix([a, b, c, d, e, f]) => Mat4::from_2d_affine(a, b, c, d, e, f),
            TransformFn::Matrix3d(vals) => Mat4::from_3d(vals),
            TransformFn::Perspective(d) => Mat4::perspective(d),
        };
        m = m.multiply(&step);
    }
    let (ox, oy, _oz) = origin;
    if ox == 0.0 && oy == 0.0 {
        return m;
    }
    // T(origin) · M · T(-origin) — origin задан в локальных px коробки.
    Mat4::translation_2d(ox, oy)
        .multiply(&m)
        .multiply(&Mat4::translation_2d(-ox, -oy))
}

/// Resolve `offset-anchor` to px relative to the box's border-box top-left.
///
/// CSS Motion Path L1 §3.3: the anchor is the point on the element that is
/// placed onto the path. The initial value `auto` resolves to the element's
/// `transform-origin`, which itself defaults to the box centre (`50% 50%`).
/// Percentages resolve against the box's own `width`/`height`.
fn motion_anchor_px(style: &ComputedStyle, width: f32, height: f32) -> (f32, f32) {
    match &style.offset_anchor {
        Some(pos) => (pos.x.resolve(width), pos.y.resolve(height)),
        None => {
            let (ox, oy, _) = style.transform_origin;
            (ox.resolve(width), oy.resolve(height))
        }
    }
}

/// Forward-матрица бокса в viewport-координатах. CSS Transforms L1 §13:
/// pivot задан в локальных px бокса, а трансформация применяется в той же
/// системе координат, в которой лежит `b.rect` (обычно viewport). Поэтому
/// итоговая матрица — `T(pivot_viewport) · M · T(-pivot_viewport)`, где
/// `pivot_viewport = b.rect.{x,y} + transform_origin`.
///
/// Возвращает `None`, если transform-список пуст (бокс не трансформирован —
/// caller должен трактовать как identity без эмиссии Push/Pop).
///
/// Симметрично `hit_test::invert_box_transform`, но возвращает прямую
/// матрицу (forward), а не обратную.
#[must_use]
pub fn forward_box_transform(b: &LayoutBox) -> Option<Mat4> {
    let has_individual = b.style.translate.is_some()
        || b.style.rotate.is_some()
        || b.style.scale.is_some();
    let has_motion = b.style.offset_path.is_some();
    if b.style.transform.is_empty() && !has_individual && !has_motion {
        return None;
    }
    let (pivot_x, pivot_y) = transform_origin_pivot(b);
    let mut m = Mat4::IDENTITY;

    // CSS Transforms L2 §2.4: individual properties compose before `transform`,
    // in order: translate → rotate → scale → transform.
    let r = TransformRef::of_box(b);
    if let Some((tx, ty)) = &b.style.translate {
        m = m.multiply(&translate_lp_matrix(tx, ty, 0.0, r));
    }
    if let Some(angle) = b.style.rotate {
        m = m.multiply(&Mat4::rotate_2d(angle));
    }
    if let Some((sx, sy)) = b.style.scale {
        m = m.multiply(&Mat4::scale_2d(sx, sy));
    }

    for f in &b.style.transform {
        let step = match *f {
            TransformFn::Translate(x, y) => Mat4::translation_2d(x, y),
            TransformFn::TranslateX(x) => Mat4::translation_2d(x, 0.0),
            TransformFn::TranslateY(y) => Mat4::translation_2d(0.0, y),
            TransformFn::TranslateZ(tz) => Mat4::translate_3d(0.0, 0.0, tz),
            TransformFn::Translate3d(tx, ty, tz) => Mat4::translate_3d(tx, ty, tz),
            TransformFn::TranslateLp(ref x, ref y, tz) => translate_lp_matrix(x, y, tz, r),
            TransformFn::Rotate(theta) => Mat4::rotate_2d(theta),
            TransformFn::RotateX(theta) => Mat4::rotate_x(theta),
            TransformFn::RotateY(theta) => Mat4::rotate_y(theta),
            TransformFn::RotateZ(theta) => Mat4::rotate_z(theta),
            TransformFn::Rotate3d(x, y, z, theta) => Mat4::rotate_3d(x, y, z, theta),
            TransformFn::Scale(sx, sy) => Mat4::scale_2d(sx, sy),
            TransformFn::ScaleX(sx) => Mat4::scale_2d(sx, 1.0),
            TransformFn::ScaleY(sy) => Mat4::scale_2d(1.0, sy),
            TransformFn::ScaleZ(sz) => Mat4::scale_3d(1.0, 1.0, sz),
            TransformFn::Scale3d(sx, sy, sz) => Mat4::scale_3d(sx, sy, sz),
            TransformFn::SkewX(a) => Mat4::skew_x(a),
            TransformFn::SkewY(a) => Mat4::skew_y(a),
            TransformFn::Matrix([a, b_, c, d, e, f]) => Mat4::from_2d_affine(a, b_, c, d, e, f),
            TransformFn::Matrix3d(vals) => Mat4::from_3d(vals),
            TransformFn::Perspective(d) => Mat4::perspective(d),
        };
        m = m.multiply(&step);
    }
    // CSS Motion Path L1: the offset transform places the box's `offset-anchor`
    // onto the path point and rotates around it. Per spec the used
    // transform-origin becomes the offset-anchor, so the whole matrix is built
    // around `rect + anchor` rather than the regular `transform-origin` pivot:
    //   final = T(rect + path) · R(θ) · m · T(-(rect + anchor))
    // where `m` is the regular transform list (applied around the anchor). The
    // anchor defaults to the box centre, so without it the box would sit
    // top-left-on-path instead of centred-on-path (off by half the box).
    if let Some(path) = &b.style.offset_path {
        let diagonal = (b.rect.width * b.rect.width + b.rect.height * b.rect.height).sqrt();
        let dist_px = b
            .style
            .offset_distance
            .resolve(b.style.font_size, Some(diagonal), Size::default())
            .unwrap_or(0.0);
        let (ax, ay) = motion_anchor_px(&b.style, b.rect.width, b.rect.height);
        if let Some(mt) = resolve_motion_transform(path, dist_px, b.style.offset_rotate, (ax, ay)) {
            let rad = mt.rotation_deg * (core::f32::consts::PI / 180.0);
            return Some(
                Mat4::translation_2d(b.rect.x + mt.translate_x, b.rect.y + mt.translate_y)
                    .multiply(&Mat4::rotate_2d(rad))
                    .multiply(&m)
                    .multiply(&Mat4::translation_2d(-(b.rect.x + ax), -(b.rect.y + ay))),
            );
        }
    }
    if pivot_x == 0.0 && pivot_y == 0.0 {
        Some(m)
    } else {
        Some(
            Mat4::translation_2d(pivot_x, pivot_y)
                .multiply(&m)
                .multiply(&Mat4::translation_2d(-pivot_x, -pivot_y)),
        )
    }
}

/// CSS Transforms L2 §4 — the **perspective matrix** a box with
/// `perspective: <length>` contributes to its children's accumulated 3D
/// transform, in viewport coordinates (the same space as
/// [`forward_box_transform`]):
///
/// `T(origin) · perspective(d) · T(-origin)`, where `origin` is
/// `perspective-origin` resolved against the box's own border box (percentages
/// of its width/height) and offset by `b.rect`'s position.
///
/// Returns `None` for `perspective: none` (a zero length is already folded
/// into `None` by the cascade, see `ComputedStyle::perspective`).
///
/// The matrix is meant to be composed **before** a child's own forward
/// transform (`P · M_child`), never folded into it: on the z = 0 plane it is
/// the identity, and its 2D-affine part is exactly the identity too, so the
/// 2D-only backends (femtovg, CPU raster) keep their orthographic flattening
/// of the child's own transform while the wgpu vertex path — which applies
/// the accumulated full 4×4 with a perspective divide — gets the projection.
#[must_use]
pub fn perspective_matrix(b: &LayoutBox) -> Option<Mat4> {
    let d = b.style.perspective?;
    if d <= 0.0 {
        return None;
    }
    let (px, py) = b.style.perspective_origin;
    let ox = b.rect.x + px.resolve(b.rect.width);
    let oy = b.rect.y + py.resolve(b.rect.height);
    Some(
        Mat4::translation_2d(ox, oy)
            .multiply(&Mat4::perspective(d))
            .multiply(&Mat4::translation_2d(-ox, -oy)),
    )
}

/// Build the forward transform matrix from a list of TransformFn with a pivot point.
///
/// Used by the animation compositor path to convert an animated `Vec<TransformFn>`
/// into a `Mat4` with the same pivot semantics as `forward_box_transform`.
/// Returns `None` for an empty list (no transform needed).
#[must_use]
pub fn transform_fns_to_matrix(fns: &[TransformFn], pivot_x: f32, pivot_y: f32, r: TransformRef) -> Option<Mat4> {
    if fns.is_empty() {
        return None;
    }
    let mut m = Mat4::IDENTITY;
    for f in fns {
        let step = match *f {
            TransformFn::Translate(x, y) => Mat4::translation_2d(x, y),
            TransformFn::TranslateX(x) => Mat4::translation_2d(x, 0.0),
            TransformFn::TranslateY(y) => Mat4::translation_2d(0.0, y),
            TransformFn::TranslateZ(tz) => Mat4::translate_3d(0.0, 0.0, tz),
            TransformFn::Translate3d(tx, ty, tz) => Mat4::translate_3d(tx, ty, tz),
            TransformFn::TranslateLp(ref x, ref y, tz) => translate_lp_matrix(x, y, tz, r),
            TransformFn::Rotate(theta) => Mat4::rotate_2d(theta),
            TransformFn::RotateX(theta) => Mat4::rotate_x(theta),
            TransformFn::RotateY(theta) => Mat4::rotate_y(theta),
            TransformFn::RotateZ(theta) => Mat4::rotate_z(theta),
            TransformFn::Rotate3d(x, y, z, theta) => Mat4::rotate_3d(x, y, z, theta),
            TransformFn::Scale(sx, sy) => Mat4::scale_2d(sx, sy),
            TransformFn::ScaleX(sx) => Mat4::scale_2d(sx, 1.0),
            TransformFn::ScaleY(sy) => Mat4::scale_2d(1.0, sy),
            TransformFn::ScaleZ(sz) => Mat4::scale_3d(1.0, 1.0, sz),
            TransformFn::Scale3d(sx, sy, sz) => Mat4::scale_3d(sx, sy, sz),
            TransformFn::SkewX(a) => Mat4::skew_x(a),
            TransformFn::SkewY(a) => Mat4::skew_y(a),
            TransformFn::Matrix([a, b, c, d, e, f_]) => Mat4::from_2d_affine(a, b, c, d, e, f_),
            TransformFn::Matrix3d(vals) => Mat4::from_3d(vals),
            TransformFn::Perspective(d) => Mat4::perspective(d),
        };
        m = m.multiply(&step);
    }
    if pivot_x == 0.0 && pivot_y == 0.0 {
        Some(m)
    } else {
        Some(
            Mat4::translation_2d(pivot_x, pivot_y)
                .multiply(&m)
                .multiply(&Mat4::translation_2d(-pivot_x, -pivot_y)),
        )
    }
}

fn overflow_creates_scroll(o: Overflow) -> bool {
    !matches!(o, Overflow::Visible)
}

fn overflow_creates_clip(o: Overflow) -> bool {
    matches!(o, Overflow::Hidden | Overflow::Clip | Overflow::Scroll | Overflow::Auto)
}

fn creates_transform(style: &ComputedStyle) -> bool {
    !style.transform.is_empty() || style.offset_path.is_some()
}

fn creates_scroll(style: &ComputedStyle) -> bool {
    overflow_creates_scroll(style.overflow_x) || overflow_creates_scroll(style.overflow_y)
}

fn creates_effect(style: &ComputedStyle) -> bool {
    style.opacity < 1.0
        || !style.filter.is_empty()
        || style.mix_blend_mode != MixBlendMode::Normal
        || style.isolation == Isolation::Isolate
}

fn creates_clip(style: &ComputedStyle) -> bool {
    style.clip_path.is_some()
        || overflow_creates_clip(style.overflow_x)
        || overflow_creates_clip(style.overflow_y)
}

/// Filter-стек считается «активным», если есть хоть одна функция, которая
/// реально меняет пиксели. Сейчас все варианты `FilterFn` это делают,
/// но `opacity(1.0)` / `brightness(1.0)` / `contrast(1.0)` / `saturate(1.0)`
/// технически no-op. Phase 0 — упрощаем: «любой filter = есть эффект».
fn has_active_filter(filters: &[FilterFn]) -> bool {
    !filters.is_empty()
}

/// Explicit heap-stack pre-order walk (LAYOUT-2 срез 2), not native
/// recursion: the four `_parent` ids are threaded down like plain parameters
/// (never read back from a deeper call — each node's own node-creation
/// decision depends only on its own style and the incoming parent ids), so
/// this is the same safe mechanical class LAYOUT-1 already converted. Each
/// new node's id is `trees.*.nodes.len()` at push time, so document order is
/// preserved by pushing children in reverse, matching the old left-to-right
/// recursion's id assignment order.
fn walk(
    root: &LayoutBox,
    transform_parent: PropertyTreeNodeId,
    scroll_parent: PropertyTreeNodeId,
    effect_parent: PropertyTreeNodeId,
    clip_parent: PropertyTreeNodeId,
    trees: &mut PropertyTrees,
) {
    let mut stack: Vec<(&LayoutBox, PropertyTreeNodeId, PropertyTreeNodeId, PropertyTreeNodeId, PropertyTreeNodeId)> =
        vec![(root, transform_parent, scroll_parent, effect_parent, clip_parent)];
    while let Some((b, transform_parent, scroll_parent, effect_parent, clip_parent)) = stack.pop() {
    let style = &b.style;
    let mut t_parent = transform_parent;
    let mut s_parent = scroll_parent;
    let mut e_parent = effect_parent;
    let mut c_parent = clip_parent;

    if box_can_own_property_node(b) {
        if creates_transform(style) {
            let id = PropertyTreeNodeId(trees.transform.nodes.len() as u32);
            let (lx, ly) = transform_origin_local(b);
            let resolved_origin = (lx, ly, style.transform_origin.2);
            let mut local = compute_local_transform(&style.transform, resolved_origin, TransformRef::of_box(b));
            // CSS Motion Path L1 (offset-path / offset-distance / offset-rotate).
            // Place the `offset-anchor` (default = transform-origin = centre) onto
            // the path point and rotate around it; the `T(-anchor)` term keeps the
            // box centred on the path rather than top-left-on-path.
            if let Some(path) = &style.offset_path {
                let diagonal =
                    (b.rect.width * b.rect.width + b.rect.height * b.rect.height).sqrt();
                let dist_px = style
                    .offset_distance
                    .resolve(style.font_size, Some(diagonal), Size::default())
                    .unwrap_or(0.0);
                let (ax, ay) = motion_anchor_px(style, b.rect.width, b.rect.height);
                if let Some(mt) = resolve_motion_transform(path, dist_px, style.offset_rotate, (ax, ay)) {
                    let motion = Mat4::translation_2d(mt.translate_x, mt.translate_y)
                        .multiply(&Mat4::rotate_2d(
                            mt.rotation_deg * (core::f32::consts::PI / 180.0),
                        ))
                        .multiply(&Mat4::translation_2d(-ax, -ay));
                    // Motion path positions first; CSS transform refines within that frame.
                    local = motion.multiply(&local);
                }
            }
            trees.transform.nodes.push(TransformNode {
                id,
                parent: Some(transform_parent),
                local,
            });
            t_parent = id;
        }

        if creates_scroll(style) {
            let id = PropertyTreeNodeId(trees.scroll.nodes.len() as u32);
            trees.scroll.nodes.push(ScrollNode {
                id,
                parent: Some(scroll_parent),
                scroll_container: b.rect,
                offset_x: 0.0,
                offset_y: 0.0,
            });
            s_parent = id;
        }

        if creates_effect(style) {
            let id = PropertyTreeNodeId(trees.effect.nodes.len() as u32);
            trees.effect.nodes.push(EffectNode {
                id,
                parent: Some(effect_parent),
                opacity: style.opacity,
                has_filter: has_active_filter(&style.filter),
                isolate: style.isolation == Isolation::Isolate
                    || style.mix_blend_mode != MixBlendMode::Normal,
            });
            e_parent = id;
        }

        if creates_clip(style) {
            let id = PropertyTreeNodeId(trees.clip.nodes.len() as u32);
            trees.clip.nodes.push(ClipNode {
                id,
                parent: Some(clip_parent),
                clip: Some(b.rect),
            });
            c_parent = id;
        }
    }

    for child in b.children.iter().rev() {
        stack.push((child, t_parent, s_parent, e_parent, c_parent));
    }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::box_tree::layout;
    use lumen_core::geom::Size;

    #[test]
    fn identity_matrix_is_identity() {
        let m = Mat4::IDENTITY;
        assert!(m.is_identity());
        assert_eq!(m.0[0], 1.0);
        assert_eq!(m.0[5], 1.0);
        assert_eq!(m.0[10], 1.0);
        assert_eq!(m.0[15], 1.0);
    }

    #[test]
    fn empty_trees_have_root_only() {
        let trees = PropertyTrees::empty();
        assert_eq!(trees.transform.nodes.len(), 1);
        assert_eq!(trees.scroll.nodes.len(), 1);
        assert_eq!(trees.effect.nodes.len(), 1);
        assert_eq!(trees.clip.nodes.len(), 1);
        assert_eq!(trees.transform.root().id, PropertyTreeNodeId::ROOT);
        assert!(trees.transform.root().local.is_identity());
    }

    #[test]
    fn effect_root_is_fully_opaque() {
        let t = EffectTree::empty();
        assert_eq!(t.root().opacity, 1.0);
        assert!(!t.root().has_filter);
        assert!(!t.root().isolate);
    }

    #[test]
    fn scroll_root_has_zero_offset() {
        let t = ScrollTree::empty();
        assert_eq!(t.root().offset_x, 0.0);
        assert_eq!(t.root().offset_y, 0.0);
    }

    #[test]
    fn clip_root_has_no_clip() {
        let t = ClipTree::empty();
        assert!(t.root().clip.is_none());
    }

    // ----- Mat4 builders -----

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn translation_matrix_sets_last_column() {
        let m = Mat4::translation_2d(7.0, -3.0);
        assert_eq!(m.0[12], 7.0);
        assert_eq!(m.0[13], -3.0);
        // Остальное — identity.
        assert_eq!(m.0[0], 1.0);
        assert_eq!(m.0[5], 1.0);
        assert_eq!(m.0[10], 1.0);
        assert_eq!(m.0[15], 1.0);
    }

    #[test]
    fn scale_matrix_sets_diagonal() {
        let m = Mat4::scale_2d(2.0, 3.0);
        assert_eq!(m.0[0], 2.0);
        assert_eq!(m.0[5], 3.0);
        assert_eq!(m.0[10], 1.0);
        assert_eq!(m.0[15], 1.0);
    }

    #[test]
    fn rotate_zero_is_identity() {
        let m = Mat4::rotate_2d(0.0);
        assert!(m.is_identity());
    }

    #[test]
    fn rotate_quarter_turn_swaps_axes() {
        let m = Mat4::rotate_2d(std::f32::consts::FRAC_PI_2);
        // [cos, sin] на col 0, [-sin, cos] на col 1.
        assert!(approx(m.0[0], 0.0));
        assert!(approx(m.0[1], 1.0));
        assert!(approx(m.0[4], -1.0));
        assert!(approx(m.0[5], 0.0));
    }

    #[test]
    fn matrix_multiply_with_identity_is_noop() {
        let m = Mat4::translation_2d(5.0, 10.0);
        let id = Mat4::IDENTITY;
        let out = m.multiply(&id);
        assert_eq!(out.0, m.0);
        let out2 = id.multiply(&m);
        assert_eq!(out2.0, m.0);
    }

    #[test]
    fn matrix_multiply_compose_left_to_right() {
        // CSS: transform: translate(10, 0) scale(2, 1).
        // Цепочка применяется right-to-left к точке: scale потом translate.
        // Точка (1, 0) → scale(2,1) → (2, 0) → translate(10, 0) → (12, 0).
        let t = Mat4::translation_2d(10.0, 0.0);
        let s = Mat4::scale_2d(2.0, 1.0);
        let m = t.multiply(&s);
        // Transform-вектор [1, 0, 0, 1]: x' = m[0]·1 + m[4]·0 + m[8]·0 + m[12]·1.
        let x_prime = m.0[0] * 1.0 + m.0[12];
        assert!(approx(x_prime, 12.0));
    }

    // ----- transform_point_2d / invert_2d_affine -----

    #[test]
    fn transform_point_2d_identity_is_noop() {
        let (x, y) = Mat4::IDENTITY.transform_point_2d(3.0, 7.0);
        assert!(approx(x, 3.0));
        assert!(approx(y, 7.0));
    }

    #[test]
    fn transform_point_2d_translate_shifts() {
        let m = Mat4::translation_2d(10.0, -5.0);
        let (x, y) = m.transform_point_2d(0.0, 0.0);
        assert!(approx(x, 10.0));
        assert!(approx(y, -5.0));
    }

    #[test]
    fn transform_point_2d_scale_multiplies() {
        let m = Mat4::scale_2d(2.0, 3.0);
        let (x, y) = m.transform_point_2d(4.0, 5.0);
        assert!(approx(x, 8.0));
        assert!(approx(y, 15.0));
    }

    #[test]
    fn invert_identity_is_identity() {
        let inv = Mat4::IDENTITY.invert_2d_affine().unwrap();
        assert!(inv.is_identity());
    }

    #[test]
    fn invert_translate_negates_offsets() {
        let m = Mat4::translation_2d(10.0, -5.0);
        let inv = m.invert_2d_affine().unwrap();
        let (x, y) = inv.transform_point_2d(10.0, -5.0);
        assert!(approx(x, 0.0));
        assert!(approx(y, 0.0));
    }

    #[test]
    fn invert_scale_reciprocates() {
        let m = Mat4::scale_2d(2.0, 4.0);
        let inv = m.invert_2d_affine().unwrap();
        let (x, y) = inv.transform_point_2d(10.0, 20.0);
        assert!(approx(x, 5.0));
        assert!(approx(y, 5.0));
    }

    #[test]
    fn invert_round_trip_translate_scale() {
        let m = Mat4::translation_2d(50.0, 30.0).multiply(&Mat4::scale_2d(2.0, 3.0));
        let inv = m.invert_2d_affine().unwrap();
        let (vx, vy) = m.transform_point_2d(7.0, 11.0);
        let (px, py) = inv.transform_point_2d(vx, vy);
        assert!(approx(px, 7.0));
        assert!(approx(py, 11.0));
    }

    #[test]
    fn invert_rotation_round_trips() {
        let m = Mat4::rotate_2d(std::f32::consts::FRAC_PI_3);
        let inv = m.invert_2d_affine().unwrap();
        let (vx, vy) = m.transform_point_2d(42.0, -7.5);
        let (px, py) = inv.transform_point_2d(vx, vy);
        assert!(approx(px, 42.0));
        assert!(approx(py, -7.5));
    }

    #[test]
    fn invert_singular_matrix_returns_none() {
        // scale(0, 0) — det == 0, инверсия невозможна.
        let singular = Mat4::scale_2d(0.0, 0.0);
        assert!(singular.invert_2d_affine().is_none());
    }

    // ----- 3D builders (CSS Transforms L2) -----

    #[test]
    fn perspective_sets_w_row() {
        let m = Mat4::perspective(800.0);
        assert!(approx(m.0[11], -1.0 / 800.0));
        // Остальное — identity.
        assert!(approx(m.0[0], 1.0));
        assert!(approx(m.0[5], 1.0));
        assert!(approx(m.0[10], 1.0));
        assert!(approx(m.0[15], 1.0));
        assert!(!m.is_2d_affine());
    }

    #[test]
    fn perspective_shrinks_far_points() {
        // perspective(d) → w' = 1 − z/d. Точка z = −d/2 (от зрителя) → w' = 1.5,
        // x' = x/1.5 — ближе к центру (уменьшение).
        let m = Mat4::perspective(800.0);
        let (x, _) = m.project_point(300.0, 0.0, -400.0);
        assert!(approx(x, 300.0 / 1.5));
    }

    #[test]
    fn perspective_magnifies_near_points() {
        // z = +d/2 (к зрителю) → w' = 0.5 → x' = x/0.5 = 2x (увеличение).
        let m = Mat4::perspective(800.0);
        let (x, _) = m.project_point(100.0, 0.0, 400.0);
        assert!(approx(x, 200.0));
    }

    #[test]
    fn translate_3d_sets_last_column() {
        let m = Mat4::translate_3d(1.0, 2.0, 3.0);
        assert_eq!(m.0[12], 1.0);
        assert_eq!(m.0[13], 2.0);
        assert_eq!(m.0[14], 3.0);
        // tz != 0 — не 2D affine.
        assert!(!m.is_2d_affine());
    }

    #[test]
    fn scale_3d_sets_diagonal() {
        let m = Mat4::scale_3d(2.0, 3.0, 4.0);
        assert_eq!(m.0[0], 2.0);
        assert_eq!(m.0[5], 3.0);
        assert_eq!(m.0[10], 4.0);
        assert!(!m.is_2d_affine());
    }

    #[test]
    fn rotate_x_quarter_turn() {
        // rotateX(90°): y' = −z, z' = y. Точка (0, 100, 0) → (0, 0) после
        // проекции (z отбрасывается), но проверим саму матрицу.
        let m = Mat4::rotate_x(std::f32::consts::FRAC_PI_2);
        assert!(approx(m.0[5], 0.0)); // cos 90 = 0
        assert!(approx(m.0[6], 1.0)); // sin
        assert!(approx(m.0[9], -1.0)); // -sin
        assert!(approx(m.0[10], 0.0));
        assert!(!m.is_2d_affine());
    }

    #[test]
    fn rotate_y_quarter_turn() {
        let m = Mat4::rotate_y(std::f32::consts::FRAC_PI_2);
        assert!(approx(m.0[0], 0.0)); // cos 90
        assert!(approx(m.0[2], -1.0)); // -sin
        assert!(approx(m.0[8], 1.0)); // sin
        assert!(approx(m.0[10], 0.0));
        assert!(!m.is_2d_affine());
    }

    #[test]
    fn rotate_z_matches_rotate_2d() {
        let theta = 0.7;
        assert_eq!(Mat4::rotate_z(theta).0, Mat4::rotate_2d(theta).0);
    }

    #[test]
    fn rotate_3d_reduces_to_axis_rotations() {
        let theta = 0.9_f32;
        let approx_m = |a: &Mat4, b: &Mat4| a.0.iter().zip(b.0.iter()).all(|(x, y)| approx(*x, *y));
        assert!(approx_m(&Mat4::rotate_3d(1.0, 0.0, 0.0, theta), &Mat4::rotate_x(theta)));
        assert!(approx_m(&Mat4::rotate_3d(0.0, 1.0, 0.0, theta), &Mat4::rotate_y(theta)));
        assert!(approx_m(&Mat4::rotate_3d(0.0, 0.0, 1.0, theta), &Mat4::rotate_z(theta)));
    }

    #[test]
    fn rotate_3d_normalizes_axis() {
        // Ненормализованная ось (2, 0, 0) даёт тот же поворот, что (1, 0, 0).
        let theta = 0.5_f32;
        let a = Mat4::rotate_3d(2.0, 0.0, 0.0, theta);
        let b = Mat4::rotate_3d(1.0, 0.0, 0.0, theta);
        assert!(a.0.iter().zip(b.0.iter()).all(|(x, y)| approx(*x, *y)));
    }

    #[test]
    fn rotate_3d_zero_axis_is_identity() {
        assert!(Mat4::rotate_3d(0.0, 0.0, 0.0, 1.0).is_identity());
    }

    #[test]
    fn from_3d_stores_column_major() {
        let vals = [
            1.0, 2.0, 3.0, 4.0, //
            5.0, 6.0, 7.0, 8.0, //
            9.0, 10.0, 11.0, 12.0, //
            13.0, 14.0, 15.0, 16.0,
        ];
        let m = Mat4::from_3d(vals);
        assert_eq!(m.0, vals);
    }

    #[test]
    fn project_point_identity_is_noop() {
        let (x, y) = Mat4::IDENTITY.project_point(5.0, -9.0, 3.0);
        assert!(approx(x, 5.0));
        assert!(approx(y, -9.0));
    }

    #[test]
    fn project_point_2d_affine_matches_transform_point_2d() {
        let m = Mat4::translation_2d(10.0, 20.0).multiply(&Mat4::scale_2d(2.0, 3.0));
        let (ax, ay) = m.transform_point_2d(4.0, 5.0);
        let (px, py) = m.project_point(4.0, 5.0, 0.0);
        assert!(approx(ax, px));
        assert!(approx(ay, py));
    }

    #[test]
    fn project_point_z_returns_depth() {
        // translate3d(0,0,30): точка z=0 → z'=30 (identity w).
        let m = Mat4::translate_3d(0.0, 0.0, 30.0);
        let (x, y, z) = m.project_point_z(5.0, 7.0, 0.0);
        assert!(approx(x, 5.0));
        assert!(approx(y, 7.0));
        assert!(approx(z, 30.0));
    }

    #[test]
    fn project_point_z_applies_perspective_divide_to_z() {
        // perspective(800) на точке z=400: w'=0.5 → z'=400/0.5=800.
        let m = Mat4::perspective(800.0);
        let (_, _, z) = m.project_point_z(0.0, 0.0, 400.0);
        assert!(approx(z, 800.0));
    }

    #[test]
    fn transform_z_ignores_perspective_divide() {
        // transform_z берёт сырой z (без деления на w'): для perspective(800)
        // и z=400 это просто m10*z = 400, в отличие от project_point_z.
        let m = Mat4::perspective(800.0);
        assert!(approx(m.transform_z(0.0, 0.0, 400.0), 400.0));
    }

    #[test]
    fn transform_z_picks_up_translate_z() {
        let m = Mat4::translate_3d(0.0, 0.0, -50.0);
        assert!(approx(m.transform_z(10.0, 20.0, 0.0), -50.0));
    }

    #[test]
    fn transform_z_rotate_x_moves_plane_in_depth() {
        // rotateX(90°): z' = sin·y + cos·z = 1·y. Точка y=100, z=0 → z'=100.
        let m = Mat4::rotate_x(std::f32::consts::FRAC_PI_2);
        assert!(approx(m.transform_z(0.0, 100.0, 0.0), 100.0));
    }

    #[test]
    fn is_2d_affine_true_for_2d_builders() {
        assert!(Mat4::IDENTITY.is_2d_affine());
        assert!(Mat4::translation_2d(5.0, 7.0).is_2d_affine());
        assert!(Mat4::scale_2d(2.0, 3.0).is_2d_affine());
        assert!(Mat4::rotate_2d(1.1).is_2d_affine());
        assert!(Mat4::skew_x(0.3).is_2d_affine());
        assert!(Mat4::from_2d_affine(1.0, 0.2, 0.3, 1.0, 4.0, 5.0).is_2d_affine());
    }

    #[test]
    fn is_2d_affine_false_for_3d_builders() {
        assert!(!Mat4::perspective(500.0).is_2d_affine());
        assert!(!Mat4::rotate_x(0.5).is_2d_affine());
        assert!(!Mat4::rotate_y(0.5).is_2d_affine());
        assert!(!Mat4::translate_3d(0.0, 0.0, 10.0).is_2d_affine());
        assert!(!Mat4::scale_3d(1.0, 1.0, 2.0).is_2d_affine());
    }

    // ----- Build PropertyTrees из layout-дерева -----

    fn build(html: &str, css: &str) -> PropertyTrees {
        let doc = lumen_html_parser::parse(html);
        let sheet = lumen_css_parser::parse(css);
        let root = layout(&doc, &sheet, Size::new(800.0, 600.0));
        PropertyTrees::build(&root)
    }

    #[test]
    fn build_from_empty_document_keeps_only_roots() {
        let trees = build("<p>a</p><p>b</p>", "");
        assert_eq!(trees.transform.nodes.len(), 1);
        assert_eq!(trees.scroll.nodes.len(), 1);
        assert_eq!(trees.effect.nodes.len(), 1);
        assert_eq!(trees.clip.nodes.len(), 1);
    }

    #[test]
    fn transform_property_creates_transform_node() {
        let trees = build("<div>x</div>", "div { transform: translate(10px, 20px); }");
        assert_eq!(trees.transform.nodes.len(), 2);
        let n = &trees.transform.nodes[1];
        assert_eq!(n.parent, Some(PropertyTreeNodeId::ROOT));
        assert!(!n.local.is_identity());
    }

    #[test]
    fn no_transform_keeps_one_transform_node() {
        let trees = build("<div>x</div>", "");
        assert_eq!(trees.transform.nodes.len(), 1);
    }

    #[test]
    fn opacity_lt_one_creates_effect_node() {
        let trees = build("<div>x</div>", "div { opacity: 0.5; }");
        assert_eq!(trees.effect.nodes.len(), 2);
        let n = &trees.effect.nodes[1];
        assert!(approx(n.opacity, 0.5));
        assert!(!n.has_filter);
        assert!(!n.isolate);
    }

    #[test]
    fn opacity_one_does_not_create_effect_node() {
        let trees = build("<div>x</div>", "div { opacity: 1; }");
        assert_eq!(trees.effect.nodes.len(), 1);
    }

    // BUG-1810: a replaced media box owns property-tree nodes like `Image`.
    #[test]
    fn opacity_on_replaced_media_creates_effect_node() {
        let trees = build(
            "<canvas></canvas><video></video><iframe></iframe><audio controls></audio>",
            "canvas, video, iframe, audio { opacity: 0.5; }",
        );
        assert_eq!(trees.effect.nodes.len(), 5, "root + one effect node per media box");
    }

    #[test]
    fn filter_creates_effect_node_with_has_filter_set() {
        let trees = build("<div>x</div>", "div { filter: blur(2px); }");
        assert_eq!(trees.effect.nodes.len(), 2);
        assert!(trees.effect.nodes[1].has_filter);
    }

    #[test]
    fn isolation_isolate_creates_isolated_effect_node() {
        let trees = build("<div>x</div>", "div { isolation: isolate; }");
        assert_eq!(trees.effect.nodes.len(), 2);
        assert!(trees.effect.nodes[1].isolate);
    }

    #[test]
    fn mix_blend_mode_marks_effect_isolated() {
        let trees = build("<div>x</div>", "div { mix-blend-mode: multiply; }");
        assert_eq!(trees.effect.nodes.len(), 2);
        assert!(trees.effect.nodes[1].isolate);
    }

    #[test]
    fn overflow_hidden_creates_scroll_and_clip_nodes() {
        let trees = build("<div>x</div>", "div { overflow: hidden; width: 100px; height: 50px; }");
        assert_eq!(trees.scroll.nodes.len(), 2);
        assert_eq!(trees.clip.nodes.len(), 2);
        let scroll = &trees.scroll.nodes[1];
        assert_eq!(scroll.offset_x, 0.0);
        assert!(scroll.scroll_container.size().width > 0.0);
        let clip = &trees.clip.nodes[1];
        assert!(clip.clip.is_some());
    }

    #[test]
    fn overflow_visible_creates_no_scroll_or_clip() {
        let trees = build("<div>x</div>", "div { overflow: visible; }");
        assert_eq!(trees.scroll.nodes.len(), 1);
        assert_eq!(trees.clip.nodes.len(), 1);
    }

    #[test]
    fn clip_path_alone_creates_clip_node_without_scroll() {
        let trees = build(
            "<div>x</div>",
            "div { clip-path: circle(50px at 50px 50px); }",
        );
        assert_eq!(trees.clip.nodes.len(), 2);
        assert_eq!(trees.scroll.nodes.len(), 1);
    }

    #[test]
    fn nested_transforms_form_chain() {
        // .outer transform → .inner transform: parent inner = outer-узел.
        let trees = build(
            r#"<div class="outer"><div class="inner">x</div></div>"#,
            ".outer { transform: scale(2); } .inner { transform: rotate(45deg); }",
        );
        assert_eq!(trees.transform.nodes.len(), 3);
        let outer_id = trees.transform.nodes[1].id;
        assert_eq!(trees.transform.nodes[1].parent, Some(PropertyTreeNodeId::ROOT));
        assert_eq!(trees.transform.nodes[2].parent, Some(outer_id));
    }

    #[test]
    fn descendant_skips_parent_node_when_no_intermediate() {
        // .outer effect (opacity), .skip пустой стиль, .inner effect (filter).
        // inner.effect.parent = outer.effect, не root.
        let trees = build(
            r#"<div class="outer"><div class="skip"><div class="inner">x</div></div></div>"#,
            ".outer { opacity: 0.5; } .inner { filter: blur(1px); }",
        );
        assert_eq!(trees.effect.nodes.len(), 3);
        let outer_id = trees.effect.nodes[1].id;
        assert_eq!(trees.effect.nodes[2].parent, Some(outer_id));
    }

    #[test]
    fn unrelated_trees_do_not_share_parent_chain() {
        // .a — только transform; .b (потомок .a) — только opacity.
        // В TransformTree: root → A. В EffectTree: root → B (parent root,
        // потому что A не вкладывал effect-узел).
        let trees = build(
            r#"<div class="a"><div class="b">x</div></div>"#,
            ".a { transform: scale(2); } .b { opacity: 0.5; }",
        );
        assert_eq!(trees.transform.nodes.len(), 2);
        assert_eq!(trees.effect.nodes.len(), 2);
        assert_eq!(trees.transform.nodes[1].parent, Some(PropertyTreeNodeId::ROOT));
        assert_eq!(trees.effect.nodes[1].parent, Some(PropertyTreeNodeId::ROOT));
    }

    #[test]
    fn anonymous_inline_run_does_not_emit_property_node() {
        // <p>текст</p> — параграф = Block, без триггеров. Inline-run внутри
        // — анонимный, не должен порождать узлы (даже если бы как-то
        // унаследовал opacity).
        let trees = build("<p>just text</p>", "p { opacity: 0.5; }");
        // Один effect-узел от <p>, не больше.
        assert_eq!(trees.effect.nodes.len(), 2);
    }

    #[test]
    fn build_walks_whole_subtree() {
        // Пять div-ов на одном уровне — каждый со своим триггером, должны
        // дать пять transform-узлов плюс root.
        let html = "<div></div>".repeat(5);
        let css = "div { transform: scale(1.5); }";
        let trees = build(&html, css);
        assert_eq!(trees.transform.nodes.len(), 6);
    }

    // ----- CSS Motion Path L1 (offset-path / offset-distance / offset-rotate) -----

    #[test]
    fn offset_path_alone_creates_transform_node() {
        // offset-path без CSS transform тоже должен породить TransformNode.
        let trees = build(
            "<div>x</div>",
            r#"div { width:100px; height:100px; offset-path: path("M 0 0 L 200 0"); offset-distance: 50px; }"#,
        );
        assert_eq!(trees.transform.nodes.len(), 2);
        let n = &trees.transform.nodes[1];
        assert!(!n.local.is_identity());
    }

    #[test]
    fn offset_path_at_zero_distance_centres_anchor_on_path_start() {
        // offset-distance: 0 → offset-anchor (центр 50,50 у 100×100 бокса)
        // садится на начало пути (0,0). Значит бокс сдвигается на (-50,-50):
        // его центр уезжает к началу пути, а не его top-left (CSS Motion Path L1
        // §3.3 — anchor-on-path, не corner-on-path).
        let trees = build(
            "<div>x</div>",
            r#"div { width:100px; height:100px; offset-path: path("M 0 0 L 200 0"); offset-distance: 0px; offset-rotate: 0deg; }"#,
        );
        assert_eq!(trees.transform.nodes.len(), 2);
        let n = &trees.transform.nodes[1];
        assert!(!n.local.is_identity());
        assert!(approx(n.local.0[12], -50.0), "tx={}", n.local.0[12]);
        assert!(approx(n.local.0[13], -50.0), "ty={}", n.local.0[13]);
    }

    #[test]
    fn offset_path_combined_with_css_transform_composes() {
        // offset-path + CSS transform → оба учитываются: matrix non-identity.
        let trees = build(
            "<div>x</div>",
            r#"div { width:100px; height:100px; offset-path: path("M 0 0 L 200 0"); offset-distance: 30px; transform: scale(2); }"#,
        );
        assert_eq!(trees.transform.nodes.len(), 2);
        let n = &trees.transform.nodes[1];
        assert!(!n.local.is_identity());
        // С scale(2) должен иметь элемент (0,0) = 2.0 (масштаб).
        assert!(approx(n.local.0[0], 2.0));
    }

    #[test]
    fn offset_path_none_no_transform_node() {
        // offset-path: none — не создаёт TransformNode (нет ни path, ни transform).
        let trees = build("<div>x</div>", "div { offset-path: none; }");
        assert_eq!(trees.transform.nodes.len(), 1);
    }
}
