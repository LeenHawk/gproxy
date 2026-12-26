import { Component, type ReactNode } from "react"
import { ErrorState } from "./states"

/** A page that breaks leaves the rest of the console usable. */
export class Boundary extends Component<{ children: ReactNode }, { error?: unknown }> {
  state: { error?: unknown } = {}
  static getDerivedStateFromError(error: unknown) {
    return { error }
  }
  render() {
    return this.state.error ? <ErrorState error={this.state.error} retry={() => location.reload()} /> : this.props.children
  }
}
