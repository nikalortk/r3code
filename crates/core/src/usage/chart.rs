//! The chart of cost or tokens over the window, as T3 Code's `UsageProviderChart` draws it: one
//! smooth line per provider, each from zero.

use std::collections::HashMap;
use std::sync::Arc;

use super::{PeriodTotals, Provider};

/// Lines between gridlines.
pub const TICKS: usize = 4;
/// The room above the highest value, as a share of the plot's height.
pub const TOP: f64 = 8. / 260.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// A cubic Bézier piece of a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub from: Point,
    pub control_a: Point,
    pub control_b: Point,
    pub to: Point,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scale {
    pub max: f64,
    pub ticks: Vec<f64>,
}

impl Scale {
    /// A round top with round steps, no finer than `min_step`.
    pub fn nice(peak: f64, count: usize, min_step: f64) -> Self {
        if peak <= 0. {
            return Self { max: 0., ticks: vec![0.] };
        }
        let raw = peak / count as f64;
        let magnitude = 10f64.powf(raw.log10().floor());
        let normalized = raw / magnitude;
        let factor = if normalized > 5. {
            10.
        } else if normalized > 2. {
            5.
        } else if normalized > 1. {
            2.
        } else {
            1.
        };
        let step = (factor * magnitude).max(min_step);
        let max = (peak / step).ceil() * step;
        let mut ticks = Vec::new();
        let mut value = 0.;
        while value <= max + step * 1e-6 && ticks.len() <= 64 {
            ticks.push(value);
            value += step;
        }
        Self { max, ticks }
    }

    /// How far down the plot a value sits, from 0 at the top to 1 at the bottom.
    pub fn y(&self, value: f64) -> f64 {
        if self.max == 0. { 1. } else { 1. - value / self.max * (1. - TOP) }
    }
}

/// Each period's values, one per provider.
#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub periods: Vec<Arc<str>>,
    pub columns: Vec<[f64; Provider::ALL.len()]>,
    /// Drawn in this order: the provider with the most first, so the smaller lines stay on top.
    pub series: Vec<Provider>,
    pub scale: Scale,
}

impl Chart {
    pub fn new(periods: Vec<Arc<str>>, totals: &[PeriodTotals], tokens: bool, providers: &[Provider]) -> Self {
        let by_key: HashMap<&str, &PeriodTotals> = totals.iter().map(|period| (&*period.key, period)).collect();
        let columns: Vec<[f64; Provider::ALL.len()]> = periods
            .iter()
            .map(|period| {
                let mut column = [0.; Provider::ALL.len()];
                if let Some(totals) = by_key.get(&**period) {
                    for provider in Provider::ALL {
                        let amount = totals.of(provider);
                        column[provider.index()] = if tokens { amount.tokens } else { amount.cost };
                    }
                }
                column
            })
            .collect();
        // Each line starts at zero; summing the peaks would waste the plot's height.
        let peak = columns
            .iter()
            .flat_map(|column| providers.iter().map(|provider| column[provider.index()]))
            .fold(0., f64::max);
        // Labels show whole tokens or whole cents, so finer steps would repeat a label.
        let scale = Scale::nice(peak, TICKS, if tokens { 1. } else { 0.01 });
        let total = |provider: &Provider| columns.iter().map(|column| column[provider.index()]).sum::<f64>();
        let mut series = providers.to_vec();
        series.sort_by(|a, b| total(b).total_cmp(&total(a)));
        Self { periods, columns, series, scale }
    }

    pub fn total(&self, index: usize, providers: &[Provider]) -> f64 {
        self.columns.get(index).map_or(0., |column| providers.iter().map(|provider| column[provider.index()]).sum())
    }

    /// The line of one provider in a plot of this size.
    pub fn line(&self, provider: Provider, width: f64, height: f64) -> Vec<Segment> {
        let step = if self.periods.len() < 2 { 0. } else { width / (self.periods.len() - 1) as f64 };
        let points: Vec<Point> = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| Point { x: index as f64 * step, y: self.scale.y(column[provider.index()]) * height })
            .collect();
        curve(&points)
    }

    /// The period under a point that far across the plot, from 0 to 1.
    pub fn index_at(&self, fraction: f64) -> Option<usize> {
        if self.periods.is_empty() {
            return None;
        }
        let last = self.periods.len() - 1;
        Some(((fraction.clamp(0., 1.) * last as f64).round() as usize).min(last))
    }
}

/// Monotone cubic interpolation: the line never swings past its points.
pub fn curve(points: &[Point]) -> Vec<Segment> {
    if points.len() < 2 {
        return Vec::new();
    }
    let tangents = tangents(points);
    points
        .windows(2)
        .enumerate()
        .map(|(index, pair)| {
            let (from, to) = (pair[0], pair[1]);
            let dx = to.x - from.x;
            Segment {
                from,
                control_a: Point { x: from.x + dx / 3., y: from.y + tangents[index] * dx / 3. },
                control_b: Point { x: to.x - dx / 3., y: to.y - tangents[index + 1] * dx / 3. },
                to,
            }
        })
        .collect()
}

fn tangents(points: &[Point]) -> Vec<f64> {
    let count = points.len();
    let slopes: Vec<f64> = points
        .windows(2)
        .map(|pair| {
            let dx = pair[1].x - pair[0].x;
            if dx == 0. { 0. } else { (pair[1].y - pair[0].y) / dx }
        })
        .collect();
    let mut tangents = vec![0.; count];
    tangents[0] = slopes[0];
    tangents[count - 1] = slopes[count - 2];
    for index in 1..count - 1 {
        let (previous, next) = (slopes[index - 1], slopes[index]);
        tangents[index] = if previous * next <= 0. { 0. } else { (previous + next) / 2. };
    }
    for (index, &slope) in slopes.iter().enumerate() {
        if slope == 0. {
            tangents[index] = 0.;
            tangents[index + 1] = 0.;
            continue;
        }
        let (a, b) = (tangents[index] / slope, tangents[index + 1] / slope);
        let magnitude = a * a + b * b;
        if magnitude > 9. {
            let scale = 3. / magnitude.sqrt();
            tangents[index] = scale * a * slope;
            tangents[index + 1] = scale * b * slope;
        }
    }
    tangents
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_end_on_round_numbers() {
        assert_eq!(Scale::nice(0., 4, 1.), Scale { max: 0., ticks: vec![0.] });
        assert_eq!(Scale::nice(37., 4, 1.).ticks, [0., 10., 20., 30., 40.]);
        assert_eq!(Scale::nice(1_234_567., 4, 1.).max, 1_500_000.);
        assert_eq!(Scale::nice(0.013, 4, 0.01).ticks, [0., 0.01, 0.02]);
    }

    #[test]
    fn lines_stay_within_their_points() {
        let points = [Point { x: 0., y: 10. }, Point { x: 1., y: 0. }, Point { x: 2., y: 0. }, Point { x: 3., y: 5. }];
        let segments = curve(&points);
        assert_eq!(segments.len(), 3);
        // A flat stretch stays flat.
        assert_eq!(segments[1].control_a.y, 0.);
        assert_eq!(segments[1].control_b.y, 0.);
        let chart = Chart::new(vec!["a".into(), "b".into(), "c".into()], &[], true, &[Provider::Claude]);
        assert_eq!(chart.index_at(0.74), Some(1));
        assert_eq!(chart.index_at(0.76), Some(2));
        assert_eq!(chart.line(Provider::Claude, 100., 50.)[0].from, Point { x: 0., y: 50. });
    }
}
