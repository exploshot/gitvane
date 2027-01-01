use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, Role, SharedString, Stateful, Window, div, px, rgb};
use shared_types::{AdvisoryNotice, LicenseConcern};

use crate::atoms::{
    BadgeTone, IconButtonKind, IconName, ScrollRegion, TooltipExt, badge, icon, icon_button,
    mono_text, muted_text, named, press, tinted_badge,
};
use crate::copy;
use crate::element_ids::{
    DEPENDENCY_CARD_BODY_ID, DEPENDENCY_CARD_BROWSER_ID, DEPENDENCY_CARD_CLOSE_ID,
    DEPENDENCY_CARD_DETAILS_ID, DEPENDENCY_CARD_SELECTOR, dependency_status_id,
};
use crate::model::{
    AdvisoryVerdict, CardMisfit, DependencyCardView, DependencyDetailRowView,
    DependencyFindingView, DependencyStatus, licence_reason, severity_style,
};
use crate::molecules::{hovercard_frame, hovercard_header, hovercard_icon, hovercard_note};
use crate::symbols;
use crate::theme::{self, ThemeStyle, Tint};
use gpui_base::v_flex;

pub fn dependency_status_icon(surface: &str, key: &str, status: DependencyStatus) -> Stateful<Div> {
    let mark = div().id(ElementId::from(dependency_status_id(surface, key))).flex_none();
    named(mark, Role::Image, status.text.as_str())
        .hint(status.text)
        .child(icon(status.icon, status.tone.color()))
}

fn finding(view: &DependencyFindingView) -> Div {
    v_flex()
        .pl_2()
        .border_l_1()
        .border_color(rgb(theme::palette().border))
        .child(div().type_primary().child(SharedString::from(view.title.clone())))
        .child(muted_text(SharedString::from(view.severity.clone())))
        .child(muted_text(SharedString::from(view.summary.clone())))
        .child(muted_text(SharedString::from(view.fixed.clone())))
        .child(muted_text(SharedString::from(view.affected_versions.clone())))
        .children(view.ranges.iter().map(|range| muted_text(SharedString::from(range.clone()))))
        .child(muted_text(SharedString::from(view.licence.clone())))
}

pub fn dependency_entry(row: &DependencyDetailRowView) -> Div {
    let mut head = layout::inline(layout::NORMAL)
        .child(div().min_w_0().truncate().child(SharedString::from(row.name.clone())))
        .child(muted_text(SharedString::from(row.versions.clone())));
    if row.major_upgrade {
        head = head.child(badge(copy::DEPENDENCY_MAJOR_UPGRADE, BadgeTone::Warning));
    }
    let findings = if row.findings.is_empty() {
        div().child(muted_text(copy::DEPENDENCY_NO_FINDINGS))
    } else {
        layout::column(layout::COMPACT).children(row.findings.iter().map(finding))
    };
    layout::column(layout::COMPACT)
        .child(head)
        .child(muted_text(SharedString::from(row.release.clone())))
        .child(findings)
}

pub type DetailsAction = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn version_pill(version: &str, background: Tint, text: u32) -> Div {
    mono_text(SharedString::from(version.to_owned()), text)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .px_2()
        .radius_md()
        .bg(background.rgba())
}

fn version_change(from: &str, to: &str) -> Div {
    let palette = theme::palette();
    layout::inline(layout::NORMAL)
        .child(version_pill(from, palette.diff_deletion_bg, palette.diff_deletion_text))
        .child(hovercard_note(symbols::ARROW))
        .child(version_pill(to, palette.diff_addition_bg, palette.diff_addition_text))
}

fn card_line(
    glyph: IconName,
    color: u32,
    title: impl Into<SharedString>,
    note: Option<String>,
    details: impl IntoIterator<Item = Div>,
) -> Div {
    let head = layout::inline(layout::COMPACT)
        .flex_wrap()
        .child(div().text_color(rgb(color)).child(title.into()))
        .children(note.map(hovercard_note));
    layout::row(layout::NORMAL)
        .child(hovercard_icon(glyph, color))
        .child(layout::column(layout::COMPACT).flex_1().min_w_0().child(head).children(details))
}

fn verdict_lines(view: &DependencyCardView) -> Vec<Div> {
    let palette = theme::palette();
    let fixes = (!view.fixes.is_empty()).then(|| {
        card_line(
            IconName::ShieldCheck,
            palette.success,
            copy::dependency_card_fixes(view.fixes.len()),
            None,
            view.fixes.iter().cloned().map(hovercard_note),
        )
    });
    match &view.verdict {
        AdvisoryVerdict::Affected(cards) => cards
            .iter()
            .map(|card| {
                if card.record.notice == Some(AdvisoryNotice::Unmaintained) {
                    return card_line(
                        IconName::TriangleAlert,
                        BadgeTone::Info.color(),
                        copy::DEPENDENCY_GROUP_UNMAINTAINED.as_str(),
                        Some(card.id.clone()),
                        None,
                    );
                }
                let color =
                    severity_style(card.band).map_or(palette.danger, |(_, tone)| tone.color());
                let fixed = (!card.fixed_in.is_empty()).then(|| {
                    hovercard_note(copy::dependency_card_fixed_in(card.fixed_in.join(", ")))
                });
                card_line(IconName::ShieldX, color, card.id.clone(), None, fixed)
            })
            .chain(fixes)
            .collect(),
        AdvisoryVerdict::Clean { since } if fixes.is_none() => vec![card_line(
            IconName::Check,
            BadgeTone::Success.color(),
            copy::DEPENDENCY_CARD_CLEAN.as_str(),
            since.as_deref().map(copy::dependency_card_clean_date),
            None,
        )],
        AdvisoryVerdict::Clean { .. } => fixes.into_iter().collect(),
        AdvisoryVerdict::Unchecked(reason) => fixes
            .into_iter()
            .chain([card_line(
                IconName::ShieldQuestionMark,
                palette.text_muted,
                copy::COMMON_NOT_CHECKED_YET.as_str(),
                None,
                [hovercard_note(reason.as_str())],
            )])
            .collect(),
    }
}

fn misfit_lines(misfit: &CardMisfit) -> Div {
    let palette = theme::palette();
    let title = match &misfit.before {
        Some(_) => copy::DEPENDENCY_CARD_LICENCE_NEW,
        None => copy::DEPENDENCY_CARD_LICENCE_MISFIT,
    };
    let note = match &misfit.concern {
        LicenseConcern::StrongerThanRepository { repository } => {
            Some(copy::dependency_card_repository(repository))
        }
        concern => licence_reason(Some(&misfit.after), concern),
    };
    let pills = layout::inline(layout::NORMAL)
        .flex_wrap()
        .children(misfit.before.as_deref().map(|before| {
            layout::inline(layout::NORMAL)
                .child(badge(SharedString::from(before.to_owned()), BadgeTone::Neutral))
                .child(hovercard_note(symbols::ARROW))
        }))
        .child(badge(SharedString::from(misfit.after.clone()), BadgeTone::Warning));
    let reason = layout::column(layout::COMPACT).child(pills).children(note.map(hovercard_note));
    card_line(IconName::TriangleAlert, palette.warning, title.as_str(), None, [reason])
}

fn decision_lines(view: &DependencyCardView) -> Vec<Div> {
    let mut lines = verdict_lines(view);
    let first = match &view.verdict {
        AdvisoryVerdict::Affected(cards) => cards.len(),
        AdvisoryVerdict::Clean { .. } | AdvisoryVerdict::Unchecked(_) => 0,
    };
    if let Some(misfit) = &view.misfit {
        lines.insert(first, misfit_lines(misfit));
    }
    lines
}

fn card_body(view: &DependencyCardView) -> impl IntoElement {
    let muted = theme::palette().text_muted;
    let fact = |glyph: IconName, text: String| card_line(glyph, muted, text, None, None);
    v_flex()
        .max_h(px(theme::sized(theme::DEPENDENCY_CARD_BODY_MAX_HEIGHT_PX)))
        .gap(layout::NORMAL)
        .scroll_y_fit(DEPENDENCY_CARD_BODY_ID)
        .children(view.from.as_deref().map(|from| version_change(from, &view.version)))
        .children(decision_lines(view))
        .children(
            view.licence
                .clone()
                .filter(|_| view.misfit.is_none())
                .map(|licence| fact(IconName::Scale, licence)),
        )
        .children(
            view.released
                .clone()
                .map(|age| fact(IconName::Calendar, copy::dependency_card_released(age))),
        )
        .children(
            view.locked
                .as_deref()
                .map(|version| hovercard_note(copy::dependency_card_locked(version))),
        )
        .children(view.manifest.clone().map(hovercard_note))
}

pub fn dependency_card_border(view: &DependencyCardView) -> Option<u32> {
    let palette = theme::palette();
    let affected = matches!(&view.verdict, AdvisoryVerdict::Affected(cards)
        if cards.iter().any(|card| card.record.notice != Some(AdvisoryNotice::Unmaintained)));
    affected.then_some(palette.danger).or_else(|| view.misfit.as_ref().map(|_| palette.warning))
}

fn advisory_browser(view: &DependencyCardView) -> Option<(&'static str, DetailsAction)> {
    let AdvisoryVerdict::Affected(cards) = &view.verdict else {
        return None;
    };
    let address = cards.iter().find_map(|card| card.link.as_ref())?.address.clone();
    let open: DetailsAction = Box::new(move |_, _, cx| cx.open_url(&address));
    Some((DEPENDENCY_CARD_BROWSER_ID, open))
}

pub fn dependency_hovercard(
    view: &DependencyCardView,
    pinned: bool,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_details: Option<DetailsAction>,
) -> impl IntoElement {
    let mut title = layout::row(layout::NORMAL)
        .items_start()
        .min_w_0()
        .child(hovercard_icon(IconName::Package, theme::palette().text_muted))
        .child(div().min_w_0().child(SharedString::from(view.name.clone())))
        .child(hovercard_note(view.ecosystem).flex_none());
    if pinned {
        title = title.child(badge(copy::COMMON_PINNED, BadgeTone::Accent));
    }
    let pill = match &view.from {
        Some(_) => view.step.map(|(label, tone)| tinted_badge(label, tone)),
        None => Some(
            badge(SharedString::from(view.version.clone()), BadgeTone::Neutral)
                .font_family(theme::MONO_FONT_FAMILY),
        ),
    };
    let close = icon_button(
        DEPENDENCY_CARD_CLOSE_ID,
        IconName::X,
        copy::DEPENDENCY_DETAIL_CLOSE,
        IconButtonKind::Compact,
        press(on_close),
    );
    let header = hovercard_header()
        .border_b_0()
        .pb_0()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(title)
        .child(layout::inline(layout::COMPACT).flex_none().children(pill).child(close));
    hovercard_frame(
        DEPENDENCY_CARD_SELECTOR,
        header,
        v_flex().child(card_body(view)),
        on_details
            .map(|handler| (DEPENDENCY_CARD_DETAILS_ID, copy::DEPENDENCY_DETAILS, Some(handler))),
        advisory_browser(view),
    )
}
