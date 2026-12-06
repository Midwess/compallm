import artifact from '$houdini/artifacts/IntegratedModelAdd.js'
import type { IntegratedModelAdd$result, IntegratedModelAdd$input, IntegratedModelAdd$optimistic } from '$houdini/artifacts/IntegratedModelAdd.js'
import { MutationStore } from '$houdini/plugins/houdini-svelte/runtime/stores/mutation.js'

export class IntegratedModelAddStore extends MutationStore<IntegratedModelAdd$result, IntegratedModelAdd$input, IntegratedModelAdd$optimistic> {
    constructor() {
        super({
            artifact,
        })
    }
}
