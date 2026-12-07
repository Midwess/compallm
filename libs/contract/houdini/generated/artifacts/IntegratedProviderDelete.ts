const artifact = {
    "name": "IntegratedProviderDelete",
    "kind": "HoudiniMutation",
    "hash": "f3c950d49754d830c78b261f905261862e71b56034b7c3b7c949cb6e08774751",
    "raw": `mutation IntegratedProviderDelete($id: ID!) {
    integratedProviderDelete(id: $id) {
        node
        __typename
    }
}
`,

    "rootType": "Mutation",
    "stripVariables": [] as Array<string>,

    "selection": {
        "fields": {
            "integratedProviderDelete": {
                "type": "BooleanPayload",
                "keyRaw": "integratedProviderDelete(id: $id)",

                "selection": {
                    "fields": {
                        "node": {
                            "type": "Boolean",
                            "keyRaw": "node",
                            "visible": true,
                        },

                        "__typename": {
                            "type": "String",
                            "keyRaw": "__typename",
                        },
                    },
                },

                "visible": true,
            },
        },
    },

    "pluginData": {},

    "input": {
        "fields": {
            "id": "ID",
        },

        "types": {},

        "defaults": {},

        "runtimeScalars": {},
    },

} as const

export default artifact

export type IntegratedProviderDelete = {
	readonly "input": IntegratedProviderDelete$input;
	readonly "result": IntegratedProviderDelete$result;
};

export type IntegratedProviderDelete$result = {
	readonly integratedProviderDelete: {
		readonly node: boolean;
	};
};

export type IntegratedProviderDelete$input = {
	id: string;
};

export type IntegratedProviderDelete$optimistic = {
	readonly integratedProviderDelete?: {
		readonly node?: boolean;
	};
};

export type IntegratedProviderDelete$unmasked = {
	readonly integratedProviderDelete: {
		readonly node: boolean;
		readonly __typename: "BooleanPayload";
	};
};

export type IntegratedProviderDelete$artifact = typeof artifact

"HoudiniHash=f3c950d49754d830c78b261f905261862e71b56034b7c3b7c949cb6e08774751"
