import { useTranslation } from "react-i18next"
import type { ConfigDocument, InstanceSettings } from "@/api/types"
import type { Edit } from "@/lib/draft"
import { REMOTE, useFontPreview, type Font } from "@/lib/fonts"
import { isWebLink } from "@/lib/instance"
import { SelectField, TextField } from "@/ui/controls"
import { Section } from "@/ui/page"

export function InstanceSection({ document, edit }: { document: ConfigDocument; edit: Edit }) {
  const { t } = useTranslation()
  const { instance } = document
  useFontPreview(instance.font)
  const field = (name: Exclude<keyof InstanceSettings, "font">) => ({
    value: instance[name] ?? "",
    onChange: (value: string) => edit((current) => ({ ...current, instance: { ...current.instance, [name]: value || null } })),
  })
  const link = instance.footer_url
  return (
    <Section title={t("instance.title")} note={t("instance.note")}>
      <div className="form-grid">
        <TextField label={t("instance.name")} maxLength={64} placeholder="gyrcora" {...field("name")} />
        <TextField code type="url" label={t("instance.publicUrl")} placeholder="https://"
          error={instance.public_url && !isWebLink(instance.public_url) ? t("instance.webLink") : undefined} {...field("public_url")} />
        <TextField label={t("instance.footerText")} maxLength={300} {...field("footer_text")} />
        <TextField code type="url" label={t("instance.footerUrl")} placeholder="https://"
          error={link && !isWebLink(link) ? t("instance.webLink") : undefined} {...field("footer_url")} />
        <SelectField label={t("instance.font")} searchable={false} value={instance.font ?? ""}
          onChange={(font) => edit((current) => ({ ...current, instance: { ...current.instance, font: (font || null) as Font | null } }))}
          options={[
            { value: "", label: t("instance.font_system") },
            ...Object.entries(REMOTE).map(([value, { name }]) => ({ value, label: name })),
          ]} />
      </div>
    </Section>
  )
}
