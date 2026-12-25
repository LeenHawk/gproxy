import { useTranslation } from "react-i18next"
import type { Reading } from "@/api/types"
import { useFormat } from "@/lib/format"
import type { Problem } from "@/lib/upstream"

export function ProblemText({ problem }: { problem: Problem }) {
  const { t } = useTranslation()
  const format = useFormat()
  /** What the limit applies to. Empty if that is everything. */
  const scope = ({ scope: { models, operations } }: Reading) => [
    models === "all" ? null
      : "only" in models ? models.only.join(", ")
        : "families" in models ? models.families.map((name) => `${name}*`).join(", ")
          : t("limit.except", { models: models.except.join(", ") }),
    operations?.join(", "),
  ].filter(Boolean).join("; ")
  switch (problem.kind) {
    case "invalid": return t("problem.invalid", { reason: problem.reason })
    case "failing": return t("problem.failing", {
      count: problem.streak, target: [problem.operation, problem.model].filter(Boolean).join(" "),
    })
    default: {
      const { kind, reading, until } = problem
      const within = scope(reading)
      const name = within ? `${reading.dimension} (${within})` : reading.dimension
      return until !== null ? t(`problem.${kind}Until`, { name, time: format.relative(until) }) : t(`problem.${kind}`, { name })
    }
  }
}
