import artifact from '$houdini/artifacts/IntegratedModelUpdate.js'
import type { IntegratedModelUpdate$result, IntegratedModelUpdate$input, IntegratedModelUpdate$optimistic } from '$houdini/artifacts/IntegratedModelUpdate.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class IntegratedModelUpdateStore extends MutationStore<IntegratedModelUpdate$result, IntegratedModelUpdate$input, IntegratedModelUpdate$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
