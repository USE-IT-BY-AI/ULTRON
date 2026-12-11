from __future__ import annotations

from collections.abc import Sequence


def format_chosen_step_summary(language: str, chosen_target: str, step_summary: str) -> str:
    if language == "ar":
        return f"تم اختيار '{chosen_target}': {step_summary}"
    return f"Chose '{chosen_target}': {step_summary}"


def format_chosen_reply_prefix(language: str, chosen_target: str, summary_reply: str) -> str:
    if language == "ar":
        return f"تم اختيار '{chosen_target}': {summary_reply}"
    return f"Chosen '{chosen_target}': {summary_reply}"


def format_chosen_top_match_localized(language: str, chosen_target: str) -> str:
    if language == "ar":
        return f"تم اختيار النتيجة الأعلى تطابقاً: {chosen_target}."
    return f"Chosen top match: {chosen_target}."


def format_clarifying_question(language: str, labels: Sequence[str]) -> str:
    if language == "ar":
        opts = " أم ".join(labels)
        return f"أي هدف تقصد: {opts}؟"
    opts = " or ".join(labels)
    return f"Which target did you mean: {opts}?"


def format_unresolved_clarification_reply(language: str) -> str:
    if language == "ar":
        return "تعذر تحديد الهدف بدقة بعد سؤال التوضيح. يرجى إعادة المحاولة بتفصيل أكثر."
    return "Target remains ambiguous after clarification. Please restate with a specific target."


def format_stopped_step_reply(
    language: str,
    *,
    label: str,
    summary: str,
    completed_steps: Sequence[str],
) -> str:
    if language == "ar":
        completed_ar = ", ".join(completed_steps) if completed_steps else "لا شيء"
        return (
            f"تم إيقاف تنفيذ '{label}' ({summary}). "
            f"ما اكتمل قبل التوقف: {completed_ar}."
        )
    completed_en = ", ".join(completed_steps) if completed_steps else "none"
    return (
        f"Stopped at '{label}' ({summary}). "
        f"Completed before stopping: {completed_en}."
    )
