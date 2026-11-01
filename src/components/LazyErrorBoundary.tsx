/**
 * 懒加载错误边界（标准实践）。
 *
 * `React.lazy` 的动态 import 在 chunk 缺失/加载失败时会抛错，若无边界，
 * 整个 React 树会被卸载 → 整个窗口白屏。这里兜住错误，只让受影响的
 * 区域降级，并给出「重试」按钮（重试会重新挂载子树，再次触发 import）。
 */
import { Component, Fragment, type ErrorInfo, type ReactNode } from "react";

type Props = {
  children: ReactNode;
  /** 降级提示文案 */
  fallback?: ReactNode;
  /** 重试按钮文案 */
  retryLabel?: string;
  /** 错误上报回调（可选） */
  onError?: (error: Error, info: ErrorInfo) => void;
};

type State = {
  error: Error | null;
  /** 重试计数，作为 key 强制重新挂载子树 */
  attempt: number;
};

export class LazyErrorBoundary extends Component<Props, State> {
  state: State = { error: null, attempt: 0 };

  static getDerivedStateFromError(error: Error): Partial<State> {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    this.props.onError?.(error, info);
  }

  private retry = (): void => {
    this.setState((s) => ({ error: null, attempt: s.attempt + 1 }));
  };

  render(): ReactNode {
    const { error, attempt } = this.state;
    if (!error) return <Fragment key={attempt}>{this.props.children}</Fragment>;
    return (
      <div className="lazy-error" role="alert">
        <span className="lazy-error-text">{this.props.fallback ?? "加载失败"}</span>
        <button type="button" className="toolbar-button" onClick={this.retry}>
          {this.props.retryLabel ?? "重试"}
        </button>
      </div>
    );
  }
}
