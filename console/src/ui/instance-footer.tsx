import { isWebLink, useInstance } from "@/lib/instance"

export function InstanceFooter() {
  const { data } = useInstance()
  if (!data?.footer_text) return null
  return (
    <footer className="instance-footer">
      {data.footer_url && isWebLink(data.footer_url)
        ? <a className="link" href={data.footer_url} target="_blank" rel="noopener noreferrer">{data.footer_text}</a>
        : data.footer_text}
    </footer>
  )
}
