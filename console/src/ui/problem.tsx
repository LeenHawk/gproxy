import { useTranslation } from "react-i18next"
import { useFormat } from "@/lib/format"
import { resetsAt, type Problem } from "@/lib/upstream"

export function ProblemText({ problem }: { problem: Problem }) {
  const { t } = useTranslation()
  const format = useFormat()
  switch (problem.kind) {
    case "invalid": return t("problem.invalid", { reason: problem.reason })
    case "failing": return t("problem.failing", {
      count: problem.streak, target: [problem.operation, problem.model].filter(Boolean).join(" "),
    })
    default: {
      const at = resetsAt(problem.reading)
      const name = problem.reading.dimension
      return at ? t(`problem.${problem.kind}Until`, { name, time: format.relative(at) }) : t(`problem.${problem.kind}`, { name })
    }
  }
}
