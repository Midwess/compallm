<script lang="ts">
  import { entranceMotion } from './motion'
  import type { ElementProps } from './shared'
  let {
    children,
    order = 0,
    subtle = false,
    axis = 'vertical',
    ...props
  }: ElementProps & { order?: number; subtle?: boolean; axis?: 'vertical' | 'horizontal' } = $props()
</script>

<div {...props} use:entranceMotion={{ order, subtle, axis }}>{@render children?.()}</div>
